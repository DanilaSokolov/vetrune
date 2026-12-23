//! The Wayland seat spans DRM cards. A connector, CRTC or plane handle is
//! meaningful only on its owning card. Never use a handle as a global id.
use super::{cards, kms, open, vulkan::Gpu, Card, LibSeatSession, Result};
use std::{env, path::PathBuf, rc::Rc};

pub(super) struct Node {
    pub path: PathBuf,
    pub card: Card,
    pub gpu: Gpu,
}

pub(super) struct Devices {
    session: LibSeatSession,
    nodes: Vec<Rc<Node>>,
    // Keep the original unqualified connector names on the first GPU. This
    // lets existing single-GPU profiles survive adding/removing another card.
    base: Option<PathBuf>,
}

impl Devices {
    pub fn new(session: LibSeatSession) -> Self {
        Self {
            session,
            nodes: Vec::new(),
            base: None,
        }
    }

    pub fn get(&self, mode: &kms::Output) -> &Node {
        &self.nodes[mode.gpu]
    }

    /// Re-probe after dropping scanouts to capture the original VT routing.
    /// Keep the Vulkan device alive for an unchanged card, including while
    /// the user moves a cable to another connector on it.
    pub fn scan(&mut self, startup: bool) -> Result<Vec<kms::Output>> {
        let mut paths = cards(&self.session)?;
        paths.sort_by_key(|path| Some(path) != self.base.as_ref());
        let mut nodes = Vec::new();
        let mut modes = Vec::new();
        for path in paths {
            let result = if let Some(node) = self.nodes.iter().find(|n| n.path == path) {
                kms::select_all(&node.card).map(|outputs| (node.clone(), outputs))
            } else {
                open(&mut self.session, &path).map(|(card, outputs, gpu)| {
                    (
                        Rc::new(Node {
                            path: path.clone(),
                            card,
                            gpu,
                        }),
                        outputs,
                    )
                })
            };
            let (node, outputs) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    eprintln!("Vetrune DRM: skipping {} ({error})", path.display());
                    continue;
                }
            };
            if outputs.is_empty() {
                continue;
            }
            let prefix = path.file_name().unwrap_or_default().to_string_lossy();
            let base = self.base.get_or_insert_with(|| path.clone());
            let label = format!("{prefix} · {}", node.gpu.name());
            for mut mode in outputs {
                if modes.len() == 32 {
                    break;
                }
                if path != *base {
                    mode.name = format!("{prefix}-{}", mode.name);
                }
                mode.gpu = nodes.len();
                mode.gpu_name = label.clone();
                modes.push(mode);
            }
            nodes.push(node);
            if modes.len() == 32
                || env::var_os("VETRUNE_DRM_CONNECTOR").is_some_and(|v| !v.is_empty())
            {
                break;
            }
        }
        if let Ok(primary) = env::var("VETRUNE_DRM_PRIMARY") {
            modes.sort_by_key(|mode| !mode.name.eq_ignore_ascii_case(&primary));
        }
        if startup {
            let main = modes
                .first_mut()
                .ok_or("no connected KMS output with a hardware Vulkan adapter")?;
            // Virtual desktop preferences belong to the nested backend.
            // Native displays have their own saved connector layouts.
            if let Ok(size) = env::var("VETRUNE_RESOLUTION") {
                if !size.is_empty() && size != "auto" {
                    main.mode = kms::choose_mode(&main.available_modes, Some(&size))?;
                    main.refresh = kms::mode_refresh(main.mode);
                    main.automatic = false;
                }
            }
        }
        let mut x = 0;
        for mode in &mut modes {
            mode.position = (x, 0);
            x += i32::from(mode.mode.size().0);
        }
        self.nodes = nodes;
        Ok(modes)
    }
}

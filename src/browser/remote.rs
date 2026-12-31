//! At most one visible read and one write. Replies wake egui instead of polling
//! the network. Leaving a directory drops the receiver for its stale result.
use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

enum Work {
    Rows(Vec<Entry>),
    Preview(Preview),
    Launch(PathBuf),
    Changed(PathBuf),
}
type Reply = Result<Work, String>;
type Job = Receiver<Reply>;

#[derive(Default)]
pub(super) struct Remote {
    ctx: Context,
    read: Option<Job>,
    write: Option<Job>,
}

impl Remote {
    pub(super) fn new(ctx: &Context) -> Self {
        Self {
            ctx: ctx.clone(),
            read: None,
            write: None,
        }
    }
    pub(super) fn pending(&self) -> bool {
        self.write.is_some()
    }
    pub(super) fn loading(&self) -> bool {
        self.read.is_some()
    }
    pub(super) fn status(&self) -> Option<&'static str> {
        if self.pending() {
            Some("places.working")
        } else if self.loading() {
            Some("places.loading")
        } else {
            None
        }
    }
    pub(super) fn cancel_read(&mut self) {
        self.read = None;
    }
    fn start(&self, f: impl FnOnce() -> std::io::Result<Work> + Send + 'static) -> Job {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        rx
    }
    fn take(slot: &mut Option<Job>) -> Option<Reply> {
        let result = match slot.as_ref()?.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Disconnected) => Err(tr("places.failed").into()),
            Err(TryRecvError::Empty) => return None,
        };
        *slot = None;
        Some(result)
    }
}

impl Browser {
    pub(super) fn poll_remote(&mut self) {
        for result in [
            Remote::take(&mut self.remote.read),
            Remote::take(&mut self.remote.write),
        ]
        .into_iter()
        .flatten()
        {
            match result {
                Err(e) => self.error = e,
                Ok(Work::Rows(rows)) => {
                    self.selected = self
                        .selected
                        .take()
                        .filter(|p| rows.iter().any(|e| e.path == *p));
                    self.rows = Rc::new(rows);
                }
                Ok(Work::Preview(preview)) => self.preview = Some(preview),
                Ok(Work::Launch(path)) => {
                    match crate::session_proxy::command("vetrune-editor")
                        .arg(path)
                        .spawn()
                    {
                        Ok(mut child) => {
                            std::thread::spawn(move || child.wait());
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
                Ok(Work::Changed(path)) => {
                    if path.parent() == Some(&self.path) {
                        if path
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with('.'))
                        {
                            self.hidden = true;
                        }
                        self.reload();
                        self.selected = Some(path);
                    }
                }
            }
        }
    }

    pub(super) fn read_remote(&mut self, path: PathBuf) -> bool {
        if self.path != path {
            self.selected = None;
            self.rows = Rc::new(Vec::new());
            self.query.clear();
        }
        self.error.clear();
        self.path = path.clone();
        let hidden = self.hidden;
        self.remote.read = Some(self.remote.start(move || {
            places::check_path(&path)?;
            files::list(&path, hidden).map(Work::Rows)
        }));
        true
    }
    pub(super) fn remote_edit(&mut self, target: Edit) {
        if self.remote.pending() {
            self.error = tr("places.busy").into();
            return;
        }
        let name = std::mem::take(&mut self.name);
        self.edit = None;
        self.error.clear();
        self.remote.write = Some(self.remote.start(move || {
            let (Edit::NewFolder(path) | Edit::NewFile(path) | Edit::Rename(path)) = &target;
            places::check_path(path)?;
            target.apply(&name).map(Work::Changed)
        }));
    }
    pub(super) fn remote_copy(&mut self, source: PathBuf, to: PathBuf) {
        if self.remote.pending() {
            self.error = tr("places.busy").into();
            return;
        }
        self.error.clear();
        self.remote.write = Some(self.remote.start(move || {
            places::check_path(&source)?;
            places::check_path(&to)?;
            fileops::copy_into(&source, &to).map(Work::Changed)
        }));
    }
    pub(super) fn remote_open(&mut self, path: PathBuf, preview: bool) {
        let ctx = self.remote.ctx.clone();
        self.error.clear();
        self.remote.read = Some(self.remote.start(move || {
            places::check_path(&path)?;
            if !preview && files::is_text_file(&path) {
                Ok(Work::Launch(path))
            } else {
                Ok(Work::Preview(Preview::new(&path, &ctx)))
            }
        }));
    }
}

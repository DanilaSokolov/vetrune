use eframe::egui::*;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{
    fs,
    sync::mpsc::{self, Receiver, Sender, TrySendError},
};

enum GpuSamplingCommand {
    Resume,
    Pause,
    Stop,
}

/// Data shown by the System Information panel.
pub struct SystemInfo {
    host_model: String,
    host_chip: String,
    host_memory: Option<u64>,
    host_cores: Option<u64>,

    linux_distribution: String,
    linux_kernel: String,
    linux_cpu: String,
    linux_architecture: String,
    linux_cores: u64,
    vm_total: Option<u64>,
    vm_available: Option<u64>,
    cgroup_limit: Option<u64>,
    cgroup_current: Option<u64>,
    disk_total: Option<u64>,
    disk_available: Option<u64>,
    gpus: Vec<crate::graphics::Gpu>,
    gpu_inbox: Option<Receiver<Vec<crate::graphics::Gpu>>>,
    gpu_control: Option<Sender<GpuSamplingCommand>>,
    gpu_visible: bool,

    last_refresh: Option<Instant>,
}

impl Default for SystemInfo {
    fn default() -> Self {
        let mut info = Self {
            host_model: env_text("VETRUNE_HOST_MODEL").unwrap_or_else(|| "Host".to_owned()),
            host_chip: env_text("VETRUNE_HOST_CHIP")
                .unwrap_or_else(|| crate::i18n::tr("Unavailable").to_owned()),
            host_memory: env_number("VETRUNE_HOST_MEMORY"),
            host_cores: env_number("VETRUNE_HOST_CORES"),
            linux_distribution: crate::i18n::tr("Unavailable").to_owned(),
            linux_kernel: crate::i18n::tr("Unavailable").to_owned(),
            linux_cpu: crate::i18n::tr("Unavailable").to_owned(),
            linux_architecture: crate::i18n::tr("Unavailable").to_owned(),
            linux_cores: 0,
            vm_total: None,
            vm_available: None,
            cgroup_limit: None,
            cgroup_current: None,
            disk_total: None,
            disk_available: None,
            gpus: Vec::new(),
            gpu_inbox: None,
            gpu_control: None,
            gpu_visible: false,
            last_refresh: None,
        };
        info.refresh();
        info
    }
}

impl SystemInfo {
    pub fn show(&mut self, ui: &mut Ui, scale: f32) {
        if let Some(inbox) = &self.gpu_inbox {
            let mut latest = None;
            while let Ok(gpus) = inbox.try_recv() {
                latest = Some(gpus);
            }
            if let Some(gpus) = latest {
                self.gpus = gpus;
            }
        }
        if self
            .last_refresh
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            self.refresh();
        }

        // Measure inside the scroll area so the scrollbar and HiDPI scaling
        // are already accounted for when choosing the number of columns.
        ScrollArea::vertical()
            .id_salt("system-information")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let gap = (12. * scale).round();
                ui.spacing_mut().item_spacing = Vec2::splat(gap);
                let wide = ui.available_width() >= 2. * 345. * scale + gap;
                let panel = vetrune_ui::frames::card().inner_margin((14. * scale).round() as i8);
                panel.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    header(ui, &self.linux_distribution, scale);
                });

                let cards = [
                    ("Physical host", Self::host as fn(&Self, &mut Ui)),
                    ("Linux session", Self::session),
                    ("Memory", Self::memory),
                    ("Container filesystem", Self::storage),
                    ("Graphics adapters", Self::graphics),
                ];
                for row in cards.chunks(if wide { 2 } else { 1 }) {
                    ui.columns(row.len(), |columns| {
                        for (column, &(title, content)) in columns.iter_mut().zip(row) {
                            panel.show(column, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = (4. + 20. * (scale - 1.)).round();
                                ui.visuals_mut().widgets.noninteractive.bg_stroke.color =
                                    Color32::from_black_alpha(24);
                                ui.label(
                                    RichText::new(crate::i18n::tr(title))
                                        .size(15. * scale)
                                        .strong(),
                                );
                                ui.add_space(2. * scale);
                                content(self, ui);
                            });
                        }
                    });
                }
            });
    }

    pub fn set_gpu_sampling_visible(&mut self, visible: bool, ctx: Context) {
        if visible {
            if self.gpu_control.is_none() {
                self.start_gpu_sampling(ctx);
            } else if !self.gpu_visible {
                if let Some(control) = &self.gpu_control {
                    let _ = control.send(GpuSamplingCommand::Resume);
                }
            }
            self.gpu_visible = true;
        } else if self.gpu_visible {
            if let Some(control) = &self.gpu_control {
                let _ = control.send(GpuSamplingCommand::Pause);
            }
            self.gpu_visible = false;
        }
    }

    fn host(&self, ui: &mut Ui) {
        value_row(ui, "Model", &self.host_model);
        value_row(ui, "Chip", &self.host_chip);
        value_row(
            ui,
            "Memory",
            &self
                .host_memory
                .map(format_bytes)
                .unwrap_or_else(unavailable),
        );
        value_row(
            ui,
            "CPU cores",
            &self
                .host_cores
                .map(|n| n.to_string())
                .unwrap_or_else(unavailable),
        );
    }

    fn session(&self, ui: &mut Ui) {
        value_row(ui, "Distribution", &self.linux_distribution);
        value_row(ui, "Kernel", &self.linux_kernel);
        value_row(ui, "Architecture", &self.linux_architecture);
        let cpu = if self.linux_cores > 0 {
            let model = if self.linux_cpu == crate::i18n::tr("Unavailable") {
                &self.linux_architecture
            } else {
                &self.linux_cpu
            };
            format!(
                "{model} · {} {}",
                self.linux_cores,
                crate::i18n::tr("vCPUs")
            )
        } else {
            self.linux_cpu.clone()
        };
        value_row(ui, "CPU", &cpu);
    }

    fn memory(&self, ui: &mut Ui) {
        if let Some(total) = self.vm_total {
            let available = self.vm_available.unwrap_or(0).min(total);
            value_row(ui, "VM total", &format_bytes(total));
            value_row(ui, "VM available", &format_bytes(available));
        } else {
            value_row(ui, "VM", crate::i18n::tr("Unavailable"));
        }
        if let Some(limit) = self.cgroup_limit {
            value_row(ui, "cgroup limit", &format_bytes(limit));
        }
        if let Some(current) = self.cgroup_current {
            value_row(ui, "cgroup used", &format_bytes(current));
        }
    }

    fn storage(&self, ui: &mut Ui) {
        if let (Some(total), Some(available)) = (self.disk_total, self.disk_available) {
            let free = available.min(total);
            value_row(ui, "Disk total", &format_bytes(total));
            value_row(ui, "Disk free", &format_bytes(free));
            value_row(ui, "Used", &format_bytes(total - free));
        } else {
            value_row(ui, "Disk", crate::i18n::tr("Unavailable"));
        }
    }

    fn graphics(&self, ui: &mut Ui) {
        if self.gpus.is_empty() {
            value_row(ui, "Graphics", crate::i18n::tr("Unavailable"));
            return;
        }
        for (index, gpu) in self.gpus.iter().enumerate() {
            if index > 0 {
                ui.add_space(8.);
            }
            let is_host = gpu.id == "macOS";
            let title = if is_host {
                crate::i18n::tr("Physical host").to_owned()
            } else {
                format!("{} {}", crate::i18n::tr("GPU"), index + 1)
            };
            ui.label(RichText::new(title).strong().color(Color32::from_gray(72)));
            value_row(ui, "Model", nonempty(&gpu.name));
            if is_host {
                if let Some(cores) = gpu.host_cores {
                    value_row(ui, "GPU cores", &cores.to_string());
                }
                if let Some(used) = gpu.used_bytes {
                    value_row(ui, "GPU system memory in use", &format_bytes(used));
                }
                continue;
            }
            {
                value_row(ui, "Driver", optional_text(gpu.driver.as_deref()));
                value_row(ui, "PCI address", &gpu.id);
                value_row(ui, "PCI ID", optional_text(gpu.pci.as_deref()));
                value_row(ui, "Link", optional_text(gpu.link.as_deref()));
            }
            value_row(
                ui,
                "VRAM",
                &gpu.total_bytes
                    .map(format_bytes)
                    .unwrap_or_else(unavailable),
            );
            value_row(
                ui,
                "Clock",
                &gpu.clock_mhz
                    .map(|value| format!("{value:.0} MHz"))
                    .unwrap_or_else(unavailable),
            );
            value_row(
                ui,
                "Temperature",
                &gpu.temp_c
                    .map(|value| format!("{value:.1} °C"))
                    .unwrap_or_else(unavailable),
            );
            value_row(
                ui,
                "Power state",
                crate::i18n::tr(if gpu.suspended { "Suspended" } else { "Active" }),
            );
        }
    }

    fn start_gpu_sampling(&mut self, ctx: Context) {
        let (tx, rx) = mpsc::sync_channel(1);
        let (control, commands) = mpsc::channel();
        std::thread::spawn(move || {
            let mut sampler = crate::graphics::Sampler::default();
            let mut active = true;
            loop {
                if !active {
                    match commands.recv() {
                        Ok(GpuSamplingCommand::Resume) => active = true,
                        Ok(GpuSamplingCommand::Pause) => continue,
                        Ok(GpuSamplingCommand::Stop) | Err(_) => break,
                    }
                    continue;
                }
                let gpus = sampler.sample();
                while let Ok(command) = commands.try_recv() {
                    match command {
                        GpuSamplingCommand::Resume => active = true,
                        GpuSamplingCommand::Pause => active = false,
                        GpuSamplingCommand::Stop => return,
                    }
                }
                if !active {
                    continue;
                }
                match tx.try_send(gpus) {
                    Ok(()) => ctx.request_repaint(),
                    Err(TrySendError::Disconnected(_)) => break,
                    Err(TrySendError::Full(_)) => (),
                }
                match commands.recv_timeout(Duration::from_secs(5)) {
                    Ok(GpuSamplingCommand::Resume) => active = true,
                    Ok(GpuSamplingCommand::Pause) => active = false,
                    Ok(GpuSamplingCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
            }
        });
        self.gpu_inbox = Some(rx);
        self.gpu_control = Some(control);
    }

    fn refresh(&mut self) {
        #[cfg(target_os = "linux")]
        self.refresh_linux();

        #[cfg(not(target_os = "linux"))]
        {
            // Host data is intentionally not inferred from non-Linux APIs:
            // VETRUNE_HOST_* is the explicit host/container boundary.
        }
        self.last_refresh = Some(Instant::now());
    }

    #[cfg(target_os = "linux")]
    fn refresh_linux(&mut self) {
        let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
        self.linux_distribution =
            parse_os_release(&os_release).unwrap_or_else(|| "Linux".to_owned());
        self.linux_kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|value| value.trim().to_owned())
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Unavailable").to_owned());
        self.linux_cpu = fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|text| parse_cpu_model(&text))
            .unwrap_or_else(|| crate::i18n::tr("Unavailable").to_owned());
        self.linux_architecture = std::env::consts::ARCH.to_owned();
        self.linux_cores = fs::read_to_string("/proc/cpuinfo")
            .ok()
            .map(|text| count_cpu_cores(&text))
            .filter(|cores| *cores > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|cores| cores.get() as u64)
                    .unwrap_or(0)
            });

        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            let (total, available) = parse_meminfo(&meminfo);
            self.vm_total = total;
            self.vm_available = available;
        }
        let (limit, current) = read_cgroup_memory();
        self.cgroup_limit = limit;
        self.cgroup_current = current;
        (self.disk_total, self.disk_available) = disk_usage(Path::new("/"));
    }
}

impl Drop for SystemInfo {
    fn drop(&mut self) {
        if let Some(control) = self.gpu_control.take() {
            let _ = control.send(GpuSamplingCommand::Stop);
        }
    }
}

fn unavailable() -> String {
    crate::i18n::tr("Unavailable").to_owned()
}

fn nonempty(value: &str) -> &str {
    (!value.trim().is_empty())
        .then_some(value)
        .unwrap_or_else(|| crate::i18n::tr("Unavailable"))
}

fn optional_text(value: Option<&str>) -> &str {
    value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::i18n::tr("Unavailable"))
}

fn header(ui: &mut Ui, distro: &str, scale: f32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(54.0, 54.0) * scale, Sense::hover());
        crate::brand::draw(ui.painter(), rect.center(), 54. * scale);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4. * scale;
            ui.add(Label::new(RichText::new(distro).size(20.0 * scale).strong()).wrap());
            ui.label(RichText::new(crate::i18n::tr("Vetrune Desktop   •   Wayland")).weak());
        });
    });
}

fn value_row(ui: &mut Ui, key: &str, value: &str) {
    ui.add(Separator::default().horizontal().spacing(1.));
    ui.horizontal_top(|ui| {
        let label_width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.42;
        ui.vertical(|ui| {
            ui.set_width(label_width);
            ui.add(
                Label::new(RichText::new(crate::i18n::tr(key)).color(Color32::from_gray(90)))
                    .wrap(),
            );
        });
        ui.with_layout(Layout::top_down(Align::RIGHT), |ui| {
            ui.add(Label::new(value).wrap().halign(Align::RIGHT));
        });
    });
}

fn env_text(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn env_number(name: &str) -> Option<u64> {
    env_text(name).and_then(|value| value.parse().ok())
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn parse_os_release(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let value = line.strip_prefix("PRETTY_NAME=")?.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(value);
        let value = value.replace("\\\"", "\"").replace("\\\\", "\\");
        (!value.is_empty()).then_some(value)
    })
}

fn parse_cpu_model(text: &str) -> Option<String> {
    ["model name", "Hardware", "Processor"]
        .iter()
        .find_map(|wanted| {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim().eq_ignore_ascii_case(wanted))
                    .then_some(value.trim().to_owned())
                    .filter(|value| !value.is_empty() && value.parse::<u64>().is_err())
            })
        })
}

fn count_cpu_cores(text: &str) -> u64 {
    let count = text
        .lines()
        .filter(|line| line.trim_start().starts_with("processor"))
        .count();
    count as u64
}

fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Some(bytes) = parse_meminfo_value(value) else {
            continue;
        };
        match key.trim() {
            "MemTotal" => total = Some(bytes),
            "MemAvailable" => available = Some(bytes),
            _ => {}
        }
    }
    (total, available)
}

fn parse_meminfo_value(value: &str) -> Option<u64> {
    let mut fields = value.split_whitespace();
    let amount: u64 = fields.next()?.parse().ok()?;
    match fields.next().unwrap_or("B") {
        "kB" => amount.checked_mul(1024),
        "MB" => amount.checked_mul(1024 * 1024),
        "GB" => amount.checked_mul(1024 * 1024 * 1024),
        _ => Some(amount),
    }
}

#[cfg(target_os = "linux")]
fn read_cgroup_memory() -> (Option<u64>, Option<u64>) {
    for (limit_path, current_path) in [
        ("/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory.current"),
        (
            "/sys/fs/cgroup/memory/memory.limit_in_bytes",
            "/sys/fs/cgroup/memory/memory.usage_in_bytes",
        ),
    ] {
        if Path::new(limit_path).exists() || Path::new(current_path).exists() {
            return (
                read_cgroup_value(limit_path),
                read_cgroup_value(current_path),
            );
        }
    }
    (None, None)
}

#[cfg(not(target_os = "linux"))]
fn read_cgroup_memory() -> (Option<u64>, Option<u64>) {
    (None, None)
}

fn read_cgroup_value(path: &str) -> Option<u64> {
    parse_cgroup_value(&fs::read_to_string(path).ok()?)
}

fn parse_cgroup_value(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() || value == "max" {
        return None;
    }
    let value = value.parse::<u64>().ok()?;
    (value < u64::MAX / 2).then_some(value)
}

#[cfg(target_os = "linux")]
fn disk_usage(path: &Path) -> (Option<u64>, Option<u64>) {
    let read = || -> Option<(u64, u64)> {
        let out = std::process::Command::new("df")
            .args(["-B1", "--output=size,avail"])
            .arg(path)
            .output()
            .ok()?;
        let lines = std::str::from_utf8(&out.stdout).ok()?;
        let mut v = lines.lines().last()?.split_whitespace();
        Some((v.next()?.parse().ok()?, v.next()?.parse().ok()?))
    };
    read()
        .map(|(total, avail)| (Some(total), Some(avail)))
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
fn disk_usage(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pretty_name_from_os_release() {
        let text = r#"NAME="Example"
PRETTY_NAME="Example Linux 1.2"
VERSION_ID="1.2"
"#;
        assert_eq!(parse_os_release(text).as_deref(), Some("Example Linux 1.2"));
    }

    #[test]
    fn parses_single_quoted_pretty_name() {
        assert_eq!(
            parse_os_release("PRETTY_NAME='Example Linux'\n").as_deref(),
            Some("Example Linux")
        );
    }

    #[test]
    fn parses_meminfo_in_bytes() {
        let text = "MemTotal:       16384 kB\nMemAvailable:    4096 kB\n";
        assert_eq!(parse_meminfo(text), (Some(16_777_216), Some(4_194_304)));
    }

    #[test]
    fn parses_cpu_model_and_core_count() {
        let text = "processor : 0\nmodel name : Example CPU\nprocessor : 1\n";
        assert_eq!(parse_cpu_model(text).as_deref(), Some("Example CPU"));
        assert_eq!(count_cpu_cores(text), 2);
        assert_eq!(parse_cpu_model("processor : 0\nprocessor : 1"), None);
    }

    #[test]
    fn parses_cgroup_limits_and_unlimited_value() {
        assert_eq!(parse_cgroup_value("1048576\n"), Some(1_048_576));
        assert_eq!(parse_cgroup_value("max\n"), None);
        assert_eq!(parse_cgroup_value("18446744073709551615"), None);
    }

    #[test]
    fn formats_binary_sizes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
    }
}

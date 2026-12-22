use crate::Smallvil;
use smithay::input::keyboard::Layout;
use std::{
    fs,
    sync::{mpsc, OnceLock},
    thread,
};

static LAYOUT_WRITER: OnceLock<mpsc::Sender<u8>> = OnceLock::new();

fn saved_layout() -> Option<u32> {
    let path = crate::preferences::path("keyboard-layout");
    let value = fs::read(path).ok()?.first().copied()?;
    match value {
        b'0' => Some(0),
        b'1' => Some(1),
        _ => None,
    }
}

fn layout_writer() -> &'static mpsc::Sender<u8> {
    LAYOUT_WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<u8>();
        thread::spawn(move || {
            while let Ok(mut value) = rx.recv() {
                while let Ok(next) = rx.try_recv() {
                    value = next;
                }
                let bytes = [b'0' + value];
                if let Err(e) = crate::preferences::write("keyboard-layout", &bytes) {
                    eprintln!("Saving keyboard layout failed: {e}");
                }
            }
        });
        tx
    })
}

impl Smallvil {
    // Match the order of the seat's XKB groups. Read the effective group
    // directly so the badge and Wayland clients always share a single state.
    pub fn layout_name(&self) -> &'static str {
        match self
            .seat
            .get_keyboard()
            .unwrap()
            .modifier_state()
            .serialized
            .layout_effective
        {
            0 => "EN",
            1 => "RU",
            _ => "",
        }
    }

    pub fn toggle_layout(&mut self) {
        let next = self
            .seat
            .get_keyboard()
            .unwrap()
            .with_xkb_state(self, |mut state| {
                state.cycle_next_layout();
                state.xkb().lock().unwrap().active_layout().0
            });
        let _ = layout_writer().send(next as u8);
    }

    pub fn set_layout(&mut self, name: &str) -> Option<&'static str> {
        let index = match name {
            "EN" => 0,
            "RU" => 1,
            _ => return None,
        };
        self.seat
            .get_keyboard()
            .unwrap()
            .with_xkb_state(self, |mut state| state.set_layout(Layout(index)));
        let _ = layout_writer().send(index as u8);
        Some(self.layout_name())
    }

    /// Restore the last group before the shell process is started. The value
    /// is deliberately limited to the two layouts configured by the seat.
    pub(crate) fn restore_layout(&mut self) {
        let Some(index) = saved_layout() else { return };
        self.seat
            .get_keyboard()
            .unwrap()
            .with_xkb_state(self, |mut state| state.set_layout(Layout(index)));
    }
}

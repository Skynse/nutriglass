//! A development aid: with `NG_SNAPSHOT=<dir>` set, the app visits every page in turn, saves a PNG of
//! each into `<dir>` and quits. `NG_SNAPSHOT_SESSION=<id>` selects a session first. Used to review the
//! layout without clicking through it by hand.

use std::path::PathBuf;

pub struct Snapshot {
    dir: PathBuf,
    pub session: Option<String>,
    /// `NG_SNAPSHOT_DEVICE=<host:port>`: connect, record ~8 s with two markers, then tour.
    pub device: Option<String>,
    pub script: u8,
    pub script_at: Option<std::time::Instant>,
    index: usize,
    frames: u32,
    waiting: bool,
}

/// What the app should do this frame.
pub enum Step {
    /// Show page `index` (wait for it to settle).
    Show(usize),
    /// Every page is saved; close the window.
    Done,
}

impl Snapshot {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("NG_SNAPSHOT")?);
        std::fs::create_dir_all(&dir).ok()?;
        let session = std::env::var("NG_SNAPSHOT_SESSION").ok();
        let device = std::env::var("NG_SNAPSHOT_DEVICE").ok();
        Some(Self { dir, session, device, script: 0, script_at: None, index: 0, frames: 0, waiting: false })
    }

    /// Advances the tour. `names` are the page names, used as file names.
    pub fn step(&mut self, ctx: &egui::Context, names: &[&str]) -> Step {
        if self.index >= names.len() {
            return Step::Done;
        }
        let saved = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = saved {
            let path = self.dir.join(format!("{:02}-{}.png", self.index, names[self.index].to_lowercase()));
            let [w, h] = image.size;
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Err(error) = image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
                eprintln!("snapshot: cannot save {}: {error}", path.display());
            }
            self.index += 1;
            self.frames = 0;
            self.waiting = false;
            ctx.request_repaint();
            return if self.index >= names.len() { Step::Done } else { Step::Show(self.index) };
        }
        self.frames += 1;
        // Give images, fonts and plots a few frames to settle before capturing.
        if self.frames > 25 && !self.waiting {
            self.waiting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint();
        Step::Show(self.index)
    }
}

//! The launcher, as the desktop one looks (`launcher/`, `docs/design-system.md`):
//! the Play page with the account, the game files and Play, and Settings.
//! Drawn in the game's window before the game takes it over.
use super::controls;
use super::draw::{Face, Rect, Renderer, hex};
use super::install::{self, Paths, Task};
use super::jni;
use super::ui::{CONTROL, GUTTER, Pointer, ROW, Ui};
use super::update::{self, Release};
use crate::account;
use horizon_theme::REKO as P;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use winit::event::{TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::platform::android::activity::AndroidApp;
use winit::window::Window;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Play,
    Mods,
    Settings,
    Account,
}

/// A text field the soft keyboard types into: the client ID, or the offline player's name.
struct Editing {
    text: String,
    /// True for the offline player's name, false for the Azure client ID.
    player: bool,
}

pub struct Launcher {
    app: AndroidApp,
    pub paths: Paths,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    pointer: Pointer,
    page: Page,
    scroll: f32,
    task: Option<Task>,
    /// The last task's failure, until another starts.
    error: Option<String>,
    sign_in: Option<account::SignIn>,
    /// The sign-in's code was opened in the browser already.
    opened_code: bool,
    accounts: account::Accounts,
    editing: Option<Editing>,
    /// The touch controls, kept in the game's horizon.txt.
    touch: bool,
    /// The launcher's own sounds, also from horizon.txt.
    sounds: bool,
    /// The start sound has played.
    greeted: bool,
    /// How far the page has slid in, 0 to 1: it animates when the page changes.
    anim: f32,
    started: Instant,
    /// The game's last crash, from its crash-reports folder.
    crash: Option<String>,
    /// The display cutout's margins in pixels, asked again when the window changes.
    insets: Option<[f32; 4]>,
    /// Where Minecraft is, and when that was last looked at: finding it
    /// hashes the client jar, too slow for every frame.
    minecraft: Option<(Option<std::path::PathBuf>, Instant)>,
    /// A newer release of the app, once the check at start found one.
    update: Arc<Mutex<Option<Release>>>,
    /// Set by Play: the arguments the game starts with.
    pub play: Option<Vec<String>>,
}

/// The display cutout's margins in pixels: left, top, right, bottom.
fn insets() -> [f32; 4] {
    let mut insets = [0.0; 4];
    if let Some(text) = jni::platform("insets", "") {
        for (inset, value) in insets.iter_mut().zip(text.split(',')) {
            *inset = value.parse().unwrap_or(0.0);
        }
    }
    insets
}

impl Launcher {
    pub fn new(app: AndroidApp, paths: Paths, crash: Option<String>) -> Self {
        let touch = horizon_client::ui_theme::preference(&paths.home, "touchControls")
            .is_none_or(|v| v != "false");
        let sounds = horizon_client::ui_theme::preference(&paths.home, "sounds")
            .is_none_or(|v| v != "false");
        let mut launcher = Self {
            app,
            paths,
            window: None,
            renderer: None,
            pointer: Pointer::default(),
            page: Page::Play,
            scroll: 0.0,
            task: None,
            error: None,
            sign_in: None,
            opened_code: false,
            accounts: account::Accounts::load(),
            editing: None,
            touch,
            sounds,
            greeted: false,
            anim: 0.0,
            started: Instant::now(),
            crash,
            insets: None,
            minecraft: None,
            update: update::check(),
            play: None,
        };
        // The app's own files first, so the version folder is there to read.
        launcher.run("Unpacking", |app, paths, log| {
            install::unpack_app(app, paths, log)
        });
        launcher
    }

    fn run(
        &mut self,
        what: &'static str,
        work: impl FnOnce(&AndroidApp, &Paths, &dyn Fn(String)) -> Result<(), String> + Send + 'static,
    ) {
        let (app, paths) = (self.app.clone(), self.paths.clone());
        self.error = None;
        self.task = Some(Task::spawn(what, move |log| work(&app, &paths, log)));
    }

    fn busy(&self) -> bool {
        self.task.is_some()
    }

    pub fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            match event_loop.create_window(Window::default_attributes().with_title("Horizon")) {
                Ok(w) => self.window = Some(Arc::new(w)),
                Err(e) => {
                    log::error!("Horizon launcher: no window: {e}");
                    return;
                }
            }
        }
        if self.renderer.is_none()
            && let Some(window) = &self.window
        {
            match Renderer::new(window.clone()) {
                Ok(r) => self.renderer = Some(r),
                Err(e) => log::error!("Horizon launcher: no renderer: {e}"),
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// The window is going away (the app left the screen): the surface goes with it.
    pub fn suspended(&mut self) {
        self.renderer = None;
    }

    /// The window and renderer go to the game: the surface must be released first.
    pub fn hand_over(&mut self) -> Option<Arc<Window>> {
        self.renderer = None;
        jni::show_keyboard(false);
        self.window.take()
    }

    pub fn window_event(&mut self, event: WindowEvent) {
        let scale = self
            .window
            .as_ref()
            .map_or(1.0, |w| w.scale_factor() as f32);
        match event {
            WindowEvent::Resized(size) => {
                self.insets = None;
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height, scale);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(r), Some(w)) = (&mut self.renderer, &self.window) {
                    let size = w.inner_size();
                    r.resize(size.width, size.height, scale_factor as f32);
                }
            }
            WindowEvent::Touch(touch) => {
                let at = (
                    touch.location.x as f32 / scale,
                    touch.location.y as f32 / scale,
                );
                match touch.phase {
                    TouchPhase::Started => self.pointer.press(at),
                    TouchPhase::Moved => self.pointer.moved(at),
                    TouchPhase::Ended => self.pointer.release(),
                    TouchPhase::Cancelled => self.pointer.cancel(),
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            _ => {}
        }
    }

    /// A game that could not start.
    pub fn failed(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Keyboard text for the field being edited, and the back gesture.
    fn typed(&mut self) {
        let typed = jni::take_typed();
        if typed.contains(&jni::Typed::Back) {
            if let Some(s) = self.sign_in.take() {
                s.cancel();
            } else if self.editing.take().is_some() {
                jni::show_keyboard(false);
            } else {
                self.page = Page::Play;
                self.scroll = 0.0;
            }
            return;
        }
        let Some(editing) = self.editing.as_mut() else {
            return;
        };
        let mut commit: Option<(String, bool)> = None;
        for t in typed {
            match t {
                jni::Typed::Back => {}
                jni::Typed::Text(text) => editing.text.push_str(&text),
                jni::Typed::Backspace => {
                    editing.text.pop();
                }
                jni::Typed::Enter => {
                    commit = Some((editing.text.trim().to_owned(), editing.player));
                    break;
                }
            }
        }
        if let Some((value, player)) = commit {
            self.editing = None;
            if player {
                self.save_player_name(&value);
            } else {
                self.save_client_id(&value);
            }
            jni::show_keyboard(false);
        }
    }

    /// Files picked to import: layouts and settings backups.
    fn picked(&mut self) {
        let picked = jni::take_picked();
        if picked.is_empty() {
            return;
        }
        let mut done = Vec::new();
        for (name, text) in picked {
            done.push(match controls::import(&name, &text, &self.paths.home) {
                Ok(controls::Imported::Layout(layout)) => format!("Imported the layout {layout}."),
                Ok(controls::Imported::Settings(n)) => {
                    self.touch =
                        horizon_client::ui_theme::preference(&self.paths.home, "touchControls")
                            .is_none_or(|v| v != "false");
                    format!("Imported {n} touch settings.")
                }
                Err(e) => e,
            });
        }
        self.error = Some(done.join(" "));
    }

    /// Keeps the offline player's name in the game's horizon-player.txt.
    fn save_player_name(&mut self, name: &str) {
        if !horizon_client::offline_name::is_valid(name) {
            self.error = Some(
                "That name cannot be used: letters, digits and _ only, 1 to 16 characters.".into(),
            );
            return;
        }
        let path = self
            .paths
            .home
            .join(horizon_client::offline_name::FILE);
        if let Err(e) = std::fs::write(&path, format!("name:{name}\n")) {
            self.error = Some(format!("The name could not be saved: {e}"));
        }
    }

    fn save_client_id(&mut self, id: &str) {
        let path = crate::backend::data_dir().join("client-id.txt");
        let _ = std::fs::create_dir_all(crate::backend::data_dir());
        let result = if id.is_empty() {
            std::fs::remove_file(&path).or(Ok(()))
        } else {
            std::fs::write(&path, id)
        };
        if let Err(e) = result {
            self.error = Some(format!("The client ID could not be saved: {e}"));
        }
    }

    pub fn about_to_wait(&mut self) {
        self.typed();
        self.picked();
        if let Some(task) = &self.task
            && let Some(done) = task.progress().done
        {
            if let Err(e) = done {
                self.error = Some(e);
            }
            self.task = None;
            self.minecraft = None;
        }
        if let Some(sign_in) = &self.sign_in {
            match sign_in.state() {
                account::SignInState::Code(code) if !self.opened_code => {
                    self.opened_code = true;
                    // The page itself: with the code in its address (`?otc=`) Microsoft
                    // refuses the sign in as a first party application's.
                    jni::platform("clipboard_set", &code.user_code);
                    jni::platform("toast", "The code is copied. Paste it on the page.");
                    jni::open_url(&code.verification_uri);
                }
                account::SignInState::Done(result) => {
                    if let Err(e) = result {
                        self.error = Some(e);
                    }
                    self.sign_in = None;
                    self.accounts = account::Accounts::load();
                }
                _ => {}
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn draw(&mut self) {
        let Some(mut renderer) = self.renderer.take() else {
            return;
        };
        if self.insets.is_none() {
            self.insets = Some(insets());
        }
        let insets = self.insets.unwrap_or_default();
        let inset = |i: usize| insets[i] / renderer.scale;
        let margins = (inset(0).max(GUTTER), inset(2).max(GUTTER));
        let pointer = std::mem::take(&mut self.pointer.tap);
        if !self.greeted {
            self.greeted = true;
            jni::sound("start");
        }
        if pointer.is_some() {
            jni::sound("click");
        }
        // The page slides in after a change; the frame loop keeps asking for
        // frames until it has landed.
        if self.anim < 1.0 {
            self.anim = (self.anim + 0.12).min(1.0);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let scroll = std::mem::take(&mut self.pointer.scroll);
        self.scroll = (self.scroll + scroll).min(0.0);
        let tap_pointer = Pointer {
            down: self.pointer.down,
            tap: pointer,
            scroll: 0.0,
        };
        let result = renderer.frame(hex(P.page, 1.0), |c| {
            let mut ui = Ui::new(c, &tap_pointer);
            self.layout(&mut ui, margins);
        });
        if let Err(e) = result {
            log::warn!("Horizon launcher: frame failed: {e}");
        }
        self.renderer = Some(renderer);
    }

    fn layout(&mut self, ui: &mut Ui, (left, right): (f32, f32)) {
        let (w, h) = (ui.c.width, ui.c.height);
        // The backdrop: a soft glow of the accent at the top, down into the page's black.
        let bands = 40;
        let band = h / bands as f32 + 1.0;
        for i in 0..bands {
            let t = i as f32 / (bands - 1) as f32;
            let t = t * t;
            ui.c.rect(
                Rect::new(0.0, i as f32 * band, w, band),
                0.0,
                blend(hex(P.plate_soft, 1.0), hex(P.page, 1.0), t.min(1.0)),
            );
        }
        ui.c.rect(
            Rect::new(0.0, 0.0, w, 2.0),
            0.0,
            hex(P.accent, 0.55),
        );
        // The signature: the wordmark, giant and faint, at the foot.
        let size = (w * 0.24).min(220.0);
        let mark_w = ui.c.measure("REKO", Face::Medium, size);
        ui.text(
            (w - mark_w) / 2.0,
            h - size * 0.82,
            "REKO",
            Face::Medium,
            size,
            hex(P.plate, 1.0),
        );
        let content = Rect::new(left, 0.0, w - left - right, h);
        // The page comes up into place after a change.
        let ease = 1.0 - (1.0 - self.anim).powi(3);
        let top = 64.0 + (1.0 - ease) * 26.0;
        let page_h = match self.page {
            Page::Play => self.play_page(ui, content, top + self.scroll),
            Page::Mods => self.mods_page(ui, content, top + self.scroll),
            Page::Settings => self.settings_page(ui, content, top + self.scroll),
            Page::Account => self.account_page(ui, content, top + self.scroll),
        };
        // Scrolling stops at the end of the page.
        let overflow = (page_h - h + 24.0).max(0.0);
        self.scroll = self.scroll.max(-overflow);
        // The bar over the page.
        ui.c.rect(Rect::new(0.0, 0.0, w, 56.0), 0.0, hex(P.page, 1.0));
        ui.text(left, 18.0, "REKO Launcher", Face::Medium, 17.0, hex(P.ink, 1.0));
        // The account, at the top right: whose game this is.
        let chip_w = 168.0f32.min(content.w * 0.34);
        let chip = Rect::new(content.right() - chip_w, 12.0, chip_w, CONTROL);
        let who = self
            .signed_in()
            .map(|a| a.name.clone())
            .or_else(|| horizon_client::offline_name::kept(&self.paths.home))
            .unwrap_or_else(|| "Account".to_owned());
        let on = self.page == Page::Account;
        ui.c.rect(
            chip,
            chip.h / 2.0,
            hex(if on { P.plate } else { P.plate_soft }, 1.0),
        );
        let dot = Rect::new(chip.x + 6.0, chip.y + (chip.h - 24.0) / 2.0, 24.0, 24.0);
        ui.c.rect(dot, 12.0, hex(P.accent, 1.0));
        let initial = who
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "R".to_owned());
        let iw = ui.c.measure(&initial, Face::Medium, 13.0);
        ui.text(
            dot.x + (24.0 - iw) / 2.0,
            dot.y + (24.0 - 13.0) / 2.0,
            &initial,
            Face::Medium,
            13.0,
            hex(P.on_accent, 1.0),
        );
        let label = ui.c.fit(&who, Face::Medium, 13.0, chip_w - 40.0);
        ui.text(
            chip.x + 36.0,
            chip.y + (chip.h - 13.0) / 2.0,
            &label,
            Face::Medium,
            13.0,
            hex(P.ink, 1.0),
        );
        if ui.tapped(chip) && !on {
            self.page = Page::Account;
            self.scroll = 0.0;
            self.anim = 0.0;
            jni::sound("open");
        }
        let mut x = chip.x - 8.0;
        for (page, label) in [
            (Page::Settings, "Settings"),
            (Page::Mods, "Mods"),
            (Page::Play, "Play"),
        ] {
            let tw = ui.c.measure(label, Face::Medium, horizon_theme::UI.px) + 28.0;
            x -= tw;
            let r = Rect::new(x, 12.0, tw, CONTROL);
            if self.page == page {
                ui.c.rect(r, r.h / 2.0, hex(P.plate, 1.0));
            }
            ui.centred(
                r,
                label,
                Face::Medium,
                horizon_theme::UI.px,
                hex(if self.page == page { P.ink } else { P.muted }, 1.0),
            );
            if ui.tapped(r) && self.page != page {
                self.page = page;
                self.scroll = 0.0;
                self.anim = 0.0;
                jni::sound(if page == Page::Play { "close" } else { "open" });
            }
            x -= 4.0;
        }
        if let Some(sign_in) = &self.sign_in {
            let state = sign_in.state();
            self.sign_in_dialog(ui, state);
        }
    }

    /// Returns the page's height.
    fn account_page(&mut self, ui: &mut Ui, r: Rect, mut y: f32) -> f32 {
        ui.text(r.x, y, "Account", Face::Medium, 28.0, hex(P.ink, 1.0));
        y += 46.0;
        let current = self.signed_in().cloned();
        let kept = horizon_client::offline_name::kept(&self.paths.home);
        let (name, kind) = match &current {
            Some(a) => (a.name.clone(), "Microsoft account".to_owned()),
            None => (
                kept.clone().unwrap_or_else(|| "Offline".to_owned()),
                "Offline player name".to_owned(),
            ),
        };
        // The account in use.
        let card = Rect::new(r.x, y, r.w, 92.0);
        ui.c.rect(card, 18.0, hex(P.plate_soft, 1.0));
        let dot = Rect::new(card.x + 18.0, card.y + 22.0, 48.0, 48.0);
        ui.c.rect(dot, 24.0, hex(P.accent, 1.0));
        let initial = name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "R".to_owned());
        let iw = ui.c.measure(&initial, Face::Medium, 22.0);
        ui.text(
            dot.x + (48.0 - iw) / 2.0,
            dot.y + (48.0 - 22.0) / 2.0,
            &initial,
            Face::Medium,
            22.0,
            hex(P.on_accent, 1.0),
        );
        let fitted = ui.c.fit(&name, Face::Medium, 20.0, card.w - 120.0);
        ui.text(
            card.x + 82.0,
            card.y + 24.0,
            &fitted,
            Face::Medium,
            20.0,
            hex(P.ink, 1.0),
        );
        ui.text(
            card.x + 82.0,
            card.y + 52.0,
            &kind,
            Face::Regular,
            13.0,
            hex(P.muted, 1.0),
        );
        y += 92.0 + 20.0;
        ui.c.rule(r.x, y, r.w, hex(P.rule, 1.0));
        let mut index = 0;
        let mut next = |y: &mut f32| {
            index += 1;
            let row = Rect::new(r.x, *y, r.w, ROW);
            *y += ROW;
            (row, index)
        };
        // The offline name.
        let (row, i) = next(&mut y);
        let editing_player = self.editing.as_ref().is_some_and(|e| e.player);
        let detail = match (&self.editing, &kept) {
            (Some(e), _) if e.player => format!("{}|", e.text),
            (_, Some(name)) => format!("{name}. The game plays with this name, signed in or not."),
            _ => "Not set. Pick the name the game calls you by.".to_owned(),
        };
        ui.row(row, i, "Offline", &detail, 90.0);
        if editing_player {
            if ui.row_button(row, "Save", true, true) {
                let name = self.editing.take().map(|e| e.text).unwrap_or_default();
                self.save_player_name(name.trim());
                jni::show_keyboard(false);
            }
        } else if ui.row_button(row, "Edit", false, self.editing.is_none()) {
            self.editing = Some(Editing {
                text: kept.unwrap_or_default(),
                player: true,
            });
            jni::take_typed();
            jni::show_keyboard(true);
        }
        // Microsoft.
        let (row, i) = next(&mut y);
        match &current {
            Some(a) => {
                ui.row(
                    row,
                    i,
                    "Microsoft",
                    &format!("Signed in as {}.", a.name),
                    90.0,
                );
                if ui.row_button(row, "Sign out", false, true) {
                    let uuid = a.uuid.clone();
                    let mut accounts = account::Accounts::load();
                    if let Err(e) = accounts
                        .remove(account::store(), &uuid)
                        .and_then(|_| accounts.save())
                    {
                        self.error = Some(e);
                    }
                    self.accounts = account::Accounts::load();
                }
            }
            None => {
                ui.row(
                    row,
                    i,
                    "Microsoft",
                    "Not signed in. Sign in to play online servers.",
                    90.0,
                );
                if ui.row_button(row, "Sign in", true, self.sign_in.is_none()) {
                    self.start_sign_in();
                }
            }
        }
        // The other accounts kept on this phone.
        let others: Vec<(String, String)> = self
            .accounts
            .accounts
            .iter()
            .filter(|a| current.as_ref().is_none_or(|c| c.uuid != a.uuid))
            .map(|a| (a.name.clone(), a.uuid.clone()))
            .collect();
        if !others.is_empty() {
            y += 12.0;
            ui.c.rule(r.x, y, r.w, hex(P.rule, 1.0));
            y += 10.0;
            ui.text(
                r.x,
                y,
                "Saved accounts",
                Face::Medium,
                13.0,
                hex(P.muted, 1.0),
            );
            y += 22.0;
            for (name, uuid) in others {
                let (row, i) = next(&mut y);
                ui.row(row, i, &name, "Saved on this phone.", 90.0);
                if ui.row_button(row, "Use", false, true) {
                    let mut accounts = account::Accounts::load();
                    accounts.selected = Some(uuid.clone());
                    if let Err(e) = accounts.save() {
                        self.error = Some(e);
                    }
                    self.accounts = account::Accounts::load();
                }
            }
        }
        y + 24.0
    }

    fn status(&self) -> &'static str {
        if self.paths.prepared() {
            "Ready"
        } else {
            "Needs preparing"
        }
    }

    fn signed_in(&self) -> Option<&account::Account> {
        self.accounts.selected()
    }

    /// Returns the page's height.
    fn play_page(&mut self, ui: &mut Ui, r: Rect, mut y: f32) -> f32 {
        let caption = format!(
            "Minecraft {} · {}",
            horizon_core::VANILLA_VERSION,
            self.status()
        );
        ui.text(r.x, y, &caption, Face::Regular, 12.0, hex(P.muted, 1.0));
        y += 20.0;
        let display = 44.0;
        ui.text(r.x, y, "REKO Launcher", Face::Medium, display, hex(P.ink, 1.0));
        // Play, the page's one main action.
        let play = Rect::new(r.right() - 148.0, y + 4.0, 148.0, 44.0);
        let ready = self.paths.prepared() && !self.busy();
        if ui.button(play, "Play", true, ready) {
            match install::game_args(&self.paths) {
                Ok(args) => self.play = Some(args),
                Err(e) => self.error = Some(e),
            }
        }
        y += ui.c.line(Face::Medium, display) + 6.0;
        let about = format!(
            "{} for Android · Minecraft: Java Edition {}, rewritten in Rust and checked against the game itself.",
            super::BUILD,
            horizon_core::VANILLA_VERSION
        );
        for line in ui.c.wrap(&about, Face::Regular, 14.0, r.w.min(620.0)) {
            ui.text(r.x, y, &line, Face::Regular, 14.0, hex(P.ink_soft, 1.0));
            y += 21.0;
        }
        y += 18.0;
        ui.c.rule(r.x, y, r.w, hex(P.rule, 1.0));
        if let Some(crash) = self.crash.clone() {
            let row = Rect::new(r.x, y, r.w, ROW);
            ui.c.rect(
                Rect::new(row.x - 10.0, row.y + row.h / 2.0 - 3.0, 6.0, 6.0),
                3.0,
                hex(P.danger, 1.0),
            );
            ui.row(row, 0, "The game crashed last time", &crash, 90.0);
            if ui.row_button(row, "Dismiss", false, true) {
                self.crash = None;
            }
            y += ROW;
        }
        let release = self.update.lock().unwrap().clone();
        if let Some(release) = release {
            let row = Rect::new(r.x, y, r.w, ROW);
            let size = format!("{} MB", release.size >> 20);
            ui.row(
                row,
                0,
                &format!("{} is out", release.name),
                &format!("A {size} download. Your worlds, settings and accounts stay."),
                110.0,
            );
            if ui.row_button(row, "Update", true, !self.busy()) {
                self.run("Updating", move |_, paths, log| {
                    update::install(&release, paths, log)
                });
            }
            y += ROW;
        }
        // 01 who plays.
        let row = Rect::new(r.x, y, r.w, ROW);
        let (name, detail) = match self.signed_in() {
            Some(a) => (format!("Playing as {}", a.name), "Your Microsoft account. Online-mode servers know you by it.".to_owned()),
            None => (
                "Not signed in".to_owned(),
                "Sign in with the Microsoft account that owns Minecraft: Java Edition. Horizon downloads the game files with it.".to_owned(),
            ),
        };
        ui.row(row, 1, &name, &detail, 110.0);
        if self.signed_in().is_none()
            && ui.row_button(row, "Sign in", false, self.sign_in.is_none())
        {
            self.start_sign_in();
        }
        y += ROW;
        // 02 the game files.
        let row = Rect::new(r.x, y, r.w, ROW);
        let detail = match self.minecraft() {
            Some(dir) if dir == self.paths.copied_minecraft() => {
                "From the Minecraft folder you copied to this phone.".to_owned()
            }
            Some(_) => "Downloaded from Mojang for your account.".to_owned(),
            None => format!(
                "Not on this phone yet. Signing in downloads it, or copy a Minecraft folder with {} to {}.",
                horizon_core::VANILLA_VERSION,
                self.paths.copied_minecraft().display()
            ),
        };
        ui.row(
            row,
            2,
            &format!("Minecraft {}", horizon_core::VANILLA_VERSION),
            &detail,
            110.0,
        );
        y += ROW;
        // 03 the resources, prepared from them.
        let row = Rect::new(r.x, y, r.w, ROW);
        let (detail, label) = if self.paths.prepared() {
            (
                "Prepared. Horizon built them from your own Minecraft.",
                "Prepare again",
            )
        } else {
            (
                "Not prepared. Horizon builds them from the files of your own Minecraft, once.",
                "Install",
            )
        };
        let wide = ui.button_width(label);
        ui.row(row, 3, "Resources", detail, wide);
        if ui.row_button(row, label, !self.paths.prepared(), !self.busy()) {
            self.prepare();
        }
        y += ROW;
        y = self.task_and_error(ui, r, y + 12.0);
        y - self.scroll
    }

    /// The Minecraft folder, looked for again every few seconds and after a task.
    fn minecraft(&mut self) -> Option<std::path::PathBuf> {
        let stale = self
            .minecraft
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() > std::time::Duration::from_secs(5));
        if stale && !self.busy() {
            self.minecraft = Some((install::minecraft(&self.paths), Instant::now()));
        }
        self.minecraft.as_ref().and_then(|(dir, _)| dir.clone())
    }

    fn prepare(&mut self) {
        let _ = std::fs::remove_file(self.paths.root.join(".local").join("prepared-by-app"));
        self.run("Installing", |app, paths, log| {
            install::install(app, paths, log)
        });
    }

    fn task_and_error(&mut self, ui: &mut Ui, r: Rect, mut y: f32) -> f32 {
        if let Some(task) = &self.task {
            let progress = task.progress();
            ui.text(r.x, y, task.what, Face::Medium, 14.0, hex(P.ink, 1.0));
            y += 22.0;
            let line = ui.c.fit(&progress.line, Face::Mono, 12.0, r.w);
            ui.text(r.x, y, &line, Face::Mono, 12.0, hex(P.muted, 1.0));
            y += 20.0;
            let t = self.started.elapsed().as_secs_f32();
            ui.progress(Rect::new(r.x, y, r.w, 3.0), None, t);
            y += 16.0;
        }
        if let Some(error) = self.error.clone() {
            for line in ui.c.wrap(&error, Face::Regular, 13.0, r.w) {
                ui.text(r.x, y, &line, Face::Regular, 13.0, hex(P.danger, 1.0));
                y += 19.0;
            }
            y += 8.0;
        }
        y
    }

    fn start_sign_in(&mut self) {
        if account::client_id().is_none() {
            self.error = Some(format!(
                "{} Set an Azure client ID in Settings to sign in.",
                account::NOT_CONFIGURED
            ));
            return;
        }
        self.opened_code = false;
        self.error = None;
        self.sign_in = Some(account::SignIn::start());
    }

    fn sign_in_dialog(&mut self, ui: &mut Ui, state: account::SignInState) {
        let (w, h) = (ui.c.width, ui.c.height);
        ui.c.rect(Rect::new(0.0, 0.0, w, h), 0.0, hex(P.page, 0.85));
        let d = Rect::new((w - 420.0) / 2.0, (h - 250.0) / 2.0, 420.0, 250.0);
        ui.c.rect(d, horizon_theme::RADIUS_PLATE, hex(P.surface, 1.0));
        let x = d.x + 24.0;
        let mut y = d.y + 22.0;
        ui.text(
            x,
            y,
            "Sign in with Microsoft",
            Face::Medium,
            20.0,
            hex(P.ink, 1.0),
        );
        y += 34.0;
        let code = match &state {
            account::SignInState::Code(code) => Some(code.clone()),
            _ => None,
        };
        match &code {
            Some(code) => {
                let text = format!("Enter this code at {}:", code.verification_uri);
                ui.text(x, y, &text, Face::Regular, 13.0, hex(P.muted, 1.0));
                y += 26.0;
                ui.text(x, y, &code.user_code, Face::Mono, 30.0, hex(P.ink, 1.0));
                y += 54.0;
            }
            None => {
                ui.text(
                    x,
                    y,
                    "Asking Microsoft for a code…",
                    Face::Regular,
                    13.0,
                    hex(P.muted, 1.0),
                );
                y += 80.0;
            }
        }
        let mut bx = x;
        if let Some(code) = &code {
            let label = "Open the page";
            let bw = ui.button_width(label);
            if ui.button(Rect::new(bx, y, bw, CONTROL), label, true, true) {
                jni::platform("clipboard_set", &code.user_code);
                jni::open_url(&code.verification_uri);
            }
            bx += bw + 8.0;
            let label = "Copy code";
            let bw = ui.button_width(label);
            if ui.button(Rect::new(bx, y, bw, CONTROL), label, false, true) {
                jni::platform("clipboard_set", &code.user_code);
            }
            bx += bw + 8.0;
        }
        let label = "Cancel";
        let bw = ui.button_width(label);
        if ui.button(Rect::new(bx, y, bw, CONTROL), label, false, true) {
            if let Some(s) = &self.sign_in {
                s.cancel();
            }
            self.sign_in = None;
        }
    }

    fn settings_page(&mut self, ui: &mut Ui, r: Rect, mut y: f32) -> f32 {
        ui.text(r.x, y, "Settings", Face::Medium, 44.0, hex(P.ink, 1.0));
        y += ui.c.line(Face::Medium, 44.0) + 4.0;
        ui.text(
            r.x,
            y,
            "Your account, the controls and the game's files.",
            Face::Regular,
            14.0,
            hex(P.muted, 1.0),
        );
        y += 34.0;
        ui.c.rule(r.x, y, r.w, hex(P.rule, 1.0));
        let mut index = 0;
        let mut next = |y: &mut f32| {
            index += 1;
            let row = Rect::new(r.x, *y, r.w, ROW);
            *y += ROW;
            (row, index)
        };
        // Microsoft account.
        let (row, i) = next(&mut y);
        match self.signed_in().cloned() {
            Some(a) => {
                ui.row(
                    row,
                    i,
                    "Microsoft account",
                    &format!("Signed in as {}.", a.name),
                    110.0,
                );
                if ui.row_button(row, "Sign out", false, true) {
                    let mut accounts = account::Accounts::load();
                    if let Err(e) = accounts
                        .remove(account::store(), &a.uuid)
                        .and_then(|_| accounts.save())
                    {
                        self.error = Some(e);
                    }
                    self.accounts = account::Accounts::load();
                }
            }
            None => {
                ui.row(
                    row,
                    i,
                    "Microsoft account",
                    "Not signed in: the game plays offline.",
                    110.0,
                );
                if ui.row_button(row, "Sign in", false, self.sign_in.is_none()) {
                    self.start_sign_in();
                }
            }
        }
        // The offline player's name: what the game and the servers call this player.
        let (row, i) = next(&mut y);
        let kept = horizon_client::offline_name::kept(&self.paths.home);
        let editing_player = self.editing.as_ref().is_some_and(|e| e.player);
        let detail = match (&self.editing, &kept) {
            (Some(e), _) if e.player => format!("{}|", e.text),
            (_, Some(name)) => format!("{name}. The game plays with this name, signed in or not."),
            _ => "Not set. The game makes one up on its first start; set it here to pick your own."
                .to_owned(),
        };
        ui.row(row, i, "Offline player name", &detail, 90.0);
        if editing_player {
            if ui.row_button(row, "Save", true, true) {
                let name = self.editing.take().map(|e| e.text).unwrap_or_default();
                self.save_player_name(name.trim());
                jni::show_keyboard(false);
            }
        } else if ui.row_button(row, "Edit", false, self.editing.is_none()) {
            self.editing = Some(Editing {
                text: kept.unwrap_or_default(),
                player: true,
            });
            jni::take_typed();
            jni::show_keyboard(true);
        }
        // The Azure app the sign-in uses.
        let (row, i) = next(&mut y);
        let editing = self.editing.as_ref().is_some_and(|e| !e.player);
        let detail = match (&self.editing, account::client_id()) {
            (Some(e), _) if !e.player => format!("{}|", e.text),
            (_, Some(id)) => id,
            (_, None) => {
                "Not set. Sign-in needs the client ID of an Azure app Mojang approved.".into()
            }
        };
        ui.row(row, i, "Azure client ID", &detail, 90.0);
        if editing {
            if ui.row_button(row, "Save", true, true) {
                let id = self.editing.take().map(|e| e.text).unwrap_or_default();
                self.save_client_id(id.trim());
                jni::show_keyboard(false);
            }
        } else if ui.row_button(row, "Edit", false, true) {
            self.editing = Some(Editing {
                text: account::client_id().unwrap_or_default(),
                player: false,
            });
            jni::take_typed();
            jni::show_keyboard(true);
        }
        // Touch controls.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Touch controls",
            "Buttons and a joystick over the game, as in Zalith Launcher 2. Off with a controller or keyboard.",
            48.0,
        );
        if let Some(on) = ui.switch(row, self.touch) {
            self.touch = on;
            set_preference(
                &self.paths.home,
                "touchControls",
                if on { "true" } else { "false" },
            );
        }
        // The launcher's sounds.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Sounds",
            "A short sound on a press, when a page opens and when the app starts.",
            48.0,
        );
        if let Some(on) = ui.switch(row, self.sounds) {
            self.sounds = on;
            set_preference(&self.paths.home, "sounds", if on { "true" } else { "false" });
        }
        // The control layout, and Zalith Launcher 2's layouts in and out.
        let (row, i) = next(&mut y);
        let layouts = controls::layouts(&self.paths.home);
        let current = controls::selected(&self.paths.home);
        let index = layouts
            .iter()
            .position(|(file, _)| *file == current)
            .unwrap_or(0);
        let name = layouts
            .get(index)
            .map_or("Default", |(_, name)| name.as_str());
        ui.row(
            row,
            i,
            "Control layout",
            &format!("{name}, {} of {}.", index + 1, layouts.len()),
            90.0,
        );
        if ui.row_button(row, "Next", false, layouts.len() > 1) {
            let (file, _) = &layouts[(index + 1) % layouts.len()];
            set_preference(&self.paths.home, "controlLayout", file);
        }
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Import and export layouts",
            "Zalith Launcher 2's layouts work as they are. Import picks layout files, or a settings backup, from Downloads or anywhere. Export saves the chosen layout where you pick.",
            190.0,
        );
        let export = ui.button_width("Export");
        let import_rect = Rect::new(
            row.right() - export - 8.0 - ui.button_width("Import"),
            row.y + (row.h - CONTROL) / 2.0,
            ui.button_width("Import"),
            CONTROL,
        );
        if ui.button(import_rect, "Import", false, true) {
            jni::platform("open_documents", "");
        }
        if ui.row_button(row, "Export", false, true) {
            match controls::export(&self.paths.home) {
                Ok((name, json)) => jni::save_document(&name, &json),
                Err(e) => self.error = Some(e),
            }
        }
        // The touch settings, backed up beside the layouts.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Back up touch settings",
            "Export saves the controls' size and opacity, gestures, the gyroscope, the menu ball, the interface and debug screen sizes and the chosen layout where you pick. Import reads the file back.",
            190.0,
        );
        let import_rect = Rect::new(
            row.right() - export - 8.0 - ui.button_width("Import"),
            row.y + (row.h - CONTROL) / 2.0,
            ui.button_width("Import"),
            CONTROL,
        );
        if ui.button(import_rect, "Import", false, true) {
            jni::platform("open_documents", "");
        }
        if ui.row_button(row, "Export", false, true) {
            jni::save_document(
                "horizon-settings.txt",
                &controls::export_settings(&self.paths.home),
            );
        }
        // Where a Minecraft folder can be copied to.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Minecraft folder",
            &format!(
                "To play without signing in, copy a Minecraft folder with {} to {} over USB.",
                horizon_core::VANILLA_VERSION,
                self.paths.copied_minecraft().display()
            ),
            0.0,
        );
        // Preparing again.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Resources",
            "Prepare them again from your Minecraft, for example after it changed.",
            140.0,
        );
        if ui.row_button(row, "Prepare again", false, !self.busy()) {
            self.prepare();
            self.page = Page::Play;
            self.scroll = 0.0;
        }
        // Copying the report that helps find what went wrong.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            "Copy diagnostics",
            "Copies this phone, the build, the game folder, the mods and the last error to the clipboard, to send when something goes wrong.",
            150.0,
        );
        if ui.row_button(row, "Copy", false, true) {
            let report = self.diagnostics();
            jni::platform("clipboard_set", &report);
            jni::platform("toast", "Diagnostics copied.");
        }
        // About.
        let (row, i) = next(&mut y);
        ui.row(
            row,
            i,
            &format!("REKO Launcher {}", super::BUILD),
            "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.",
            0.0,
        );
        y = self.task_and_error(ui, r, y + 12.0);
        y - self.scroll
    }

    /// The `.hmod` mods in the game's folder, and whether horizon-mods.txt has them on.
    fn mods(&self) -> Vec<(String, bool, u64)> {
        let dir = self.paths.home.join("horizon-mods");
        let enabled = enabled_mods(&self.paths.home);
        let mut mods: Vec<(String, bool, u64)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_hmod = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("hmod"));
                if !is_hmod {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let on = enabled.iter().any(|(id, on)| id.as_str() == stem && *on);
                mods.push((stem.to_owned(), on, size));
            }
        }
        mods.sort_by(|a, b| a.0.cmp(&b.0));
        mods
    }

    /// Turns a mod on or off in the game's horizon-mods.txt.
    fn set_mod(&self, id: &str, on: bool) {
        let path = self.paths.home.join("horizon-mods.txt");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let key = format!("mod.{id}");
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| l.split_once(':').is_none_or(|(k, _)| k.trim() != key))
            .map(str::to_owned)
            .collect();
        lines.push(format!("{key}:{}", if on { "true" } else { "false" }));
        let _ = std::fs::write(path, lines.join("\n") + "\n");
    }

    /// The mods page: the `.hmod` files the game loads, each on or off.
    fn mods_page(&mut self, ui: &mut Ui, r: Rect, mut y: f32) -> f32 {
        ui.text(r.x, y, "Mods", Face::Medium, 44.0, hex(P.ink, 1.0));
        y += ui.c.line(Face::Medium, 44.0) + 4.0;
        ui.text(
            r.x,
            y,
            "The game's own .hmod mods. Java .jar mods do not run on this engine.",
            Face::Regular,
            14.0,
            hex(P.muted, 1.0),
        );
        y += 34.0;
        ui.c.rule(r.x, y, r.w, hex(P.rule, 1.0));
        let mods = self.mods();
        if mods.is_empty() {
            y += 24.0;
            ui.text(
                r.x,
                y,
                &format!(
                    "No .hmod mods yet. Put them in {}",
                    self.paths.home.join("horizon-mods").display()
                ),
                Face::Regular,
                14.0,
                hex(P.muted, 1.0),
            );
            y += 28.0;
        }
        let mut toggled: Option<(String, bool)> = None;
        let mut removed: Option<String> = None;
        for (index, (id, on, size)) in mods.iter().enumerate() {
            let row = Rect::new(r.x, y, r.w, ROW);
            let detail = format!("{} · {} KB", if *on { "On" } else { "Off" }, size / 1024);
            let area = ui.row(row, index + 1, id, &detail, 118.0);
            if let Some(now) = ui.switch(area, *on) {
                toggled = Some((id.clone(), now));
            }
            let del = Rect::new(area.x, area.y + (area.h - CONTROL) / 2.0, 62.0, CONTROL);
            if ui.button(del, "Delete", false, true) {
                removed = Some(id.clone());
            }
            y += ROW;
        }
        if let Some((id, on)) = toggled {
            self.set_mod(&id, on);
        }
        if let Some(id) = removed {
            let path = self.paths.home.join("horizon-mods").join(format!("{id}.hmod"));
            if let Err(e) = std::fs::remove_file(&path) {
                self.error = Some(format!("Could not delete {id}: {e}"));
            }
        }
        y = self.task_and_error(ui, r, y + 12.0);
        y - self.scroll
    }

    /// The report the Copy diagnostics row puts on the clipboard.
    fn diagnostics(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("REKO Launcher {}\n", super::BUILD));
        out.push_str(&format!(
            "Device: {}\n",
            jni::platform("model", "").unwrap_or_else(|| "unknown".into())
        ));
        out.push_str(&format!("Minecraft: {}\n", horizon_core::VANILLA_VERSION));
        out.push_str(&format!("Resources prepared: {}\n", self.paths.prepared()));
        out.push_str(&format!("Game folder: {}\n", self.paths.home.display()));
        out.push_str(&format!("Mods: {}\n", self.mods().len()));
        if let Some(crash) = &self.crash {
            out.push_str(&format!("Last crash:\n{crash}\n"));
        }
        if let Some(error) = &self.error {
            out.push_str(&format!("Last error:\n{error}\n"));
        }
        out
    }
}

/// The `mod.<id>:true|false` lines of the game's horizon-mods.txt.
fn enabled_mods(dir: &std::path::Path) -> Vec<(String, bool)> {
    let text = std::fs::read_to_string(dir.join("horizon-mods.txt")).unwrap_or_default();
    let mut out: Vec<(String, bool)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Some(id) = key.trim().strip_prefix("mod.") else {
            continue;
        };
        out.push((id.to_owned(), value.trim().eq_ignore_ascii_case("true")));
    }
    out
}

/// One `key:value` line of the game's horizon.txt (`ui_theme::preference`).
fn set_preference(dir: &std::path::Path, key: &str, value: &str) {
    let path = dir.join("horizon.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| l.split_once(':').is_none_or(|(k, _)| k.trim() != key))
        .map(str::to_owned)
        .collect();
    lines.push(format!("{key}:{value}"));
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

/// One colour mixed towards another, `t` from 0 to 1.
fn blend(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    [
        mix(a[0], b[0]),
        mix(a[1], b[1]),
        mix(a[2], b[2]),
        mix(a[3], b[3]),
    ]
}

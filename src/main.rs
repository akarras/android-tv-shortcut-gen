use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::{fs, thread};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Local};
use eframe::{egui, App};
use egui::{ColorImage, Context as EguiContext, TextureHandle, Vec2};
use fs_extra::dir::CopyOptions;
use image::{imageops::FilterType, GenericImageView};
use reqwest::blocking as reqwest_blocking;
use rfd::FileDialog;
use serde::{Deserialize, Serialize};
use tracing::error;
use url::Url;
use uuid::Uuid;
use walkdir::WalkDir;
use which::which;

/* ---------- App Entry ---------- */

fn run_cli() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // Usage:
    // apkgen --cli [app_name] [package_suffix] [deeplink] [target_package] [banner_url]
    let app_name = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "CLI Shortcut".to_string());
    let package_suffix = args.get(3).cloned().unwrap_or_else(|| "cli".to_string());
    let deeplink = args
        .get(4)
        .cloned()
        .unwrap_or_else(|| "https://example.com".to_string());
    // Optional args:
    // - if the next arg looks like a URL (contains "://"), treat it as banner URL
    // - otherwise treat it as target package
    let mut target_package = String::new();
    let mut banner_url = String::new();
    if let Some(arg5) = args.get(5) {
        if arg5.contains("://") {
            banner_url = arg5.clone();
        } else {
            target_package = arg5.clone();
        }
    }
    if let Some(arg6) = args.get(6) {
        if banner_url.is_empty() && arg6.contains("://") {
            banner_url = arg6.clone();
        } else if target_package.is_empty() {
            target_package = arg6.clone();
        }
    }

    let spec = ShortcutSpec {
        base_package: "tv.shortcut".into(),
        package_suffix,
        app_name,
        deeplink,
        target_package,
        version_code: 1,
        version_name: "1.0.0".into(),
        banner_url,
        created_at: Local::now(),
    };

    let (tx, rx) = mpsc::channel();

    let id = Uuid::new_v4();
    let spec_clone = spec.clone();
    std::thread::spawn(move || {
        let res = build_shortcut_apk(id, spec_clone, None, tx.clone());
        let _ = tx.send(BuildResult::Finished { id, result: res });
    });
    // Stream logs until build finishes
    let mut final_result: Option<anyhow::Result<(PathBuf, String)>> = None;
    while let Ok(msg) = rx.recv() {
        match msg {
            BuildResult::Log { id: _, line } => {
                println!("{}", line);
            }
            BuildResult::Finished { id: _, result } => {
                final_result = Some(result);
                break;
            }
        }
    }
    match final_result.expect("build result missing") {
        Ok((apk_path, _log)) => {
            println!("APK generated at: {}", apk_path.display());

            Ok(())
        }
        Err(e) => {
            eprintln!("Build failed: {:#}", e);
            Err(e)
        }
    }
}

fn run_cli_test() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let url = args
        .get(2)
        .cloned()
        .ok_or_else(|| anyhow!("missing URL. usage: apkgen --cli-test <url> [package]"))?;
    let package = args.get(3).cloned();

    // Run synchronously and stream output
    adb_test_view(&url, package.as_deref(), |line| {
        println!("{}", line);
    })?;

    println!("adb test view: invoked");
    Ok(())
}

fn main() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "info,apkgen=debug".to_string()),
        )
        .try_init();

    // CLI mode: run generator without UI if flags are present
    if std::env::args().any(|a| a == "--cli-test") {
        return run_cli_test();
    }
    if std::env::args().any(|a| a == "--cli") {
        return run_cli();
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size(Vec2::new(1080.0, 720.0)),
        ..Default::default()
    };

    eframe::run_native(
        "APKGen - Android TV Deep Link Shortcut Builder",
        native_options,
        Box::new(|cc| Box::new(ApkGenApp::new(cc))),
    )
    .map_err(|e| anyhow!("eframe error: {e}"))
}

/* ---------- State ---------- */

struct ApkGenApp {
    env: EnvStatus,
    form: ShortcutForm,
    builds: Vec<BuildItem>,
    rx: mpsc::Receiver<BuildResult>,
    tx: mpsc::Sender<BuildResult>,
    last_error: Option<String>,
}

impl ApkGenApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx
            .style_mut(|s| s.spacing.item_spacing = egui::vec2(8.0, 8.0));
        let (tx, rx) = mpsc::channel();

        let mut app = Self {
            env: EnvStatus::gather(),
            form: ShortcutForm::default(),
            builds: vec![],
            rx,
            tx,
            last_error: None,
        };
        app.load_state().ok();
        app
    }

    fn load_state(&mut self) -> Result<()> {
        if let Some(dir) = app_data_dir() {
            let state_file = dir.join("state.json");
            if state_file.exists() {
                let bytes = fs::read(&state_file)?;
                let s: SavedState = serde_json::from_slice(&bytes)?;
                self.builds = s.builds;
                self.form.base_package = s.base_package.unwrap_or_else(|| "tv.shortcut".into());
            }
        }
        Ok(())
    }

    fn save_state(&self) -> Result<()> {
        if let Some(dir) = app_data_dir() {
            fs::create_dir_all(&dir)?;
            let state_file = dir.join("state.json");
            let s = SavedState {
                builds: self.builds.clone(),
                base_package: Some(self.form.base_package.clone()),
            };
            fs::write(state_file, serde_json::to_vec_pretty(&s)?)?;
        }
        Ok(())
    }

    fn ui_env_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Refresh env").clicked() {
                self.env = EnvStatus::gather();
            }
            ui.separator();

            Self::env_badge(ui, "ADB", self.env.adb_path.as_ref().map(|p| p.as_path()));
            ui.separator();

            Self::env_badge(
                ui,
                "JAVA",
                if self.env.java_found {
                    Some(Path::new("java"))
                } else {
                    None
                },
            );
            ui.separator();

            Self::env_badge(
                ui,
                "ANDROID_SDK_ROOT",
                self.env.android_sdk_root.as_ref().map(|p| p.as_path()),
            );

            if let Some(err) = &self.last_error {
                ui.separator();
                ui.colored_label(
                    egui::Color32::from_rgb(220, 50, 47),
                    format!("Error: {err}"),
                );
            }
        });
    }

    fn env_badge(ui: &mut egui::Ui, label: &str, present: Option<&Path>) {
        match present {
            Some(path) => {
                ui.label(
                    egui::RichText::new(format!("{label}: OK"))
                        .color(egui::Color32::from_rgb(38, 139, 210)),
                );
                ui.small(path.to_string_lossy());
            }
            None => {
                ui.label(
                    egui::RichText::new(format!("{label}: missing"))
                        .color(egui::Color32::from_rgb(220, 50, 47)),
                );
            }
        }
    }

    fn ui_form(&mut self, ui: &mut egui::Ui, ctx: &EguiContext) {
        ui.heading("New TV Shortcut");
        ui.separator();

        egui::Grid::new("form_grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label("App name");
                let app_resp = ui.text_edit_singleline(&mut self.form.app_name);
                if app_resp.changed() && !self.form.suffix_user_edited {
                    self.form.package_suffix = slug(&self.form.app_name);
                }
                ui.end_row();

                ui.label("Deep link URL");

                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.form.deeplink);

                    if ui.button("ADB test link").clicked() {
                        let id = Uuid::new_v4();
                        let tx = self.tx.clone();
                        let url = self.form.deeplink.clone();
                        let pkg = if self.form.target_package.trim().is_empty() {
                            None
                        } else {
                            Some(self.form.target_package.clone())
                        };
                        thread::spawn(move || {
                            let res = adb_test_view(&url, pkg.as_deref(), |line| {
                                let _ = tx.send(BuildResult::Log { id, line });
                            });
                            let final_line = match res {
                                Ok(_) => "adb test view: invoked".to_string(),
                                Err(e) => format!("adb test view: error: {:#}", e),
                            };
                            let _ = tx.send(BuildResult::Log {
                                id,
                                line: final_line,
                            });
                        });
                    }
                });
                ui.end_row();

                ui.label("Force package (optional)");
                ui.text_edit_singleline(&mut self.form.target_package);
                ui.end_row();

                ui.label("Base package");
                ui.text_edit_singleline(&mut self.form.base_package);
                ui.end_row();

                ui.label("Suffix");

                ui.horizontal(|ui| {
                    let resp = ui.text_edit_singleline(&mut self.form.package_suffix);

                    if ui
                        .button("Reset")
                        .on_hover_text("Resync from App name")
                        .clicked()
                    {
                        self.form.package_suffix = slug(&self.form.app_name);
                        self.form.suffix_user_edited = false;
                    }

                    if resp.changed() {
                        self.form.suffix_user_edited = true;
                    }
                });
                ui.end_row();

                ui.label("Version code");
                ui.add(
                    egui::DragValue::new(&mut self.form.version_code)
                        .speed(1)
                        .clamp_range(1..=1_000_000),
                );
                ui.end_row();

                ui.label("Version name");
                ui.text_edit_singleline(&mut self.form.version_name);
                ui.end_row();

                ui.label("Banner Icon (optional, 320x180)");
                ui.horizontal(|ui| {
                    if ui.button("Select image").clicked() {
                        if let Some(path) = FileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg"])
                            .pick_file()
                        {
                            match load_texture_from_path(ctx, &path) {
                                Ok(tex) => {
                                    self.form.icon_path = Some(path);
                                    self.form.icon_texture = Some(tex);
                                    self.form.icon_error = None;
                                }
                                Err(e) => {
                                    self.form.icon_error = Some(format!("{e:#}"));
                                    self.form.icon_path = None;
                                    self.form.icon_texture = None;
                                }
                            }
                        }
                    }
                    if let Some(p) = &self.form.icon_path {
                        ui.small(
                            p.file_name()
                                .map(|s| s.to_string_lossy())
                                .unwrap_or_default(),
                        );
                        if ui.button("Clear").clicked() {
                            self.form.icon_path = None;
                            self.form.icon_texture = None;
                            self.form.icon_error = None;
                        }
                    }
                });
                ui.end_row();

                ui.label("Banner URL (optional)");
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.form.banner_url);
                    if ui.button("Fetch URL").clicked() {
                        if !self.form.banner_url.trim().is_empty() {
                            match load_texture_from_url(ctx, &self.form.banner_url) {
                                Ok(tex) => {
                                    self.form.icon_path = None;
                                    self.form.icon_texture = Some(tex);
                                    self.form.icon_error = None;
                                }
                                Err(e) => {
                                    self.form.icon_error = Some(format!("{e:#}"));
                                }
                            }
                        }
                    }
                });
                ui.end_row();

                if let Some(err) = &self.form.icon_error {
                    ui.label("");
                    ui.colored_label(egui::Color32::from_rgb(220, 50, 47), err);
                    ui.end_row();
                }
            });

        if let Some(tex) = &self.form.icon_texture {
            ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::new(320.0, 180.0)));
        }

        ui.separator();

        let can_build = self.form.is_valid();

        if !can_build {
            ui.colored_label(
                egui::Color32::from_rgb(203, 75, 22),
                self.form
                    .validation_error_message()
                    .unwrap_or_else(|| "Fill required fields".into()),
            );
        }

        let build_btn = ui.add_enabled(can_build, egui::Button::new("Generate APK"));
        if build_btn.clicked() {
            self.start_build();
        }
    }

    fn ui_builds(&mut self, ui: &mut egui::Ui) {
        ui.heading("Generated Shortcuts");
        ui.separator();

        // drain async results
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BuildResult::Finished { id, result } => {
                    if let Some(item) = self.builds.iter_mut().find(|b| b.id == id) {
                        match result {
                            Ok((apk_path, log)) => {
                                item.status = BuildStatus::Built;
                                item.output_apk = Some(apk_path);
                                item.log = log;
                            }
                            Err(e) => {
                                item.status = BuildStatus::Failed;
                                if !item.log.is_empty() {
                                    item.log.push('\n');
                                }
                                item.log.push_str(&format!("{:#}", e));
                            }
                        }
                    }
                }
                BuildResult::Log { id, line } => {
                    if let Some(item) = self.builds.iter_mut().find(|b| b.id == id) {
                        if !item.log.is_empty() {
                            item.log.push('\n');
                        }
                        item.log.push_str(&line);
                    }
                }
            }
        }

        let mut action_open: Option<PathBuf> = None;
        let mut action_rebuild: Option<ShortcutSpec> = None;
        let mut action_install: Option<(Uuid, PathBuf)> = None;
        let mut action_uninstall: Option<(Uuid, String)> = None;
        let mut action_launch: Option<(Uuid, String)> = None;
        let mut action_delete: Option<Uuid> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in &mut self.builds {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&item.spec.app_name).strong());
                        ui.label(format!("({})", item.spec.package_name()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Delete").clicked() {
                                action_delete = Some(item.id);
                            }
                        });
                    });

                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "v{} (code {}), deep link: {}",
                            item.spec.version_name, item.spec.version_code, item.spec.deeplink
                        ));
                    });

                    ui.horizontal(|ui| {
                        match item.status {
                            BuildStatus::Queued => {
                                ui.label(
                                    egui::RichText::new("Queued").color(egui::Color32::YELLOW),
                                );
                            }
                            BuildStatus::Building => {
                                ui.spinner();
                                ui.label(
                                    egui::RichText::new("Building")
                                        .color(egui::Color32::LIGHT_BLUE),
                                );
                            }
                            BuildStatus::Built => {
                                ui.label(egui::RichText::new("Built").color(egui::Color32::GREEN));
                            }
                            BuildStatus::Failed => {
                                ui.label(egui::RichText::new("Failed").color(egui::Color32::RED));
                            }
                        }

                        if let Some(path) = &item.output_apk {
                            ui.separator();
                            ui.small(path.to_string_lossy());
                        }
                    });

                    ui.separator();

                    ui.horizontal(|ui| {
                        let open_folder_btn = ui.button("Open folder");
                        if open_folder_btn.clicked() {
                            if let Some(p) = item.output_dir() {
                                action_open = Some(p);
                            }
                        }

                        let rebuild_btn = ui.button("Rebuild");
                        if rebuild_btn.clicked() {
                            action_rebuild = Some(item.spec.clone());
                        }

                        if let Some(apk) = &item.output_apk {
                            let install_btn = ui.button("ADB install -r");
                            if install_btn.clicked() {
                                action_install = Some((item.id, apk.clone()));
                            }
                        }

                        let uninstall_btn = ui.button("ADB uninstall");
                        if uninstall_btn.clicked() {
                            action_uninstall = Some((item.id, item.spec.package_name()));
                        }

                        let launch_btn = ui.button("ADB launch (monkey)");
                        if launch_btn.clicked() {
                            action_launch = Some((item.id, item.spec.package_name()));
                        }
                    });

                    egui::CollapsingHeader::new("Logs")
                        .id_source(item.id)
                        .default_open(matches!(item.status, BuildStatus::Failed))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    ui.monospace(&item.log);
                                });
                        });
                });

                ui.add_space(8.0);
            }
        });

        // perform deferred actions
        if let Some(id) = action_delete {
            self.builds.retain(|b| b.id != id);
            let _ = self.save_state();
        }
        if let Some(p) = action_open {
            open_in_file_explorer(&p);
        }
        if let Some(spec) = action_rebuild {
            self.restart_build(spec);
        }
        if let Some((id, apk)) = action_install {
            self.start_adb_install(id, apk);
        }
        if let Some((id, pkg)) = action_uninstall {
            self.start_adb_uninstall(id, pkg);
        }
        if let Some((id, pkg)) = action_launch {
            self.start_adb_launch(id, pkg);
        }
    }

    fn start_build(&mut self) {
        self.last_error = None;
        let spec = self.form.to_spec();
        let id = Uuid::new_v4();

        let mut item = BuildItem::new(id, spec.clone());
        item.status = BuildStatus::Building;
        item.log = "Starting build...".into();
        self.builds.insert(0, item);

        let tx = self.tx.clone();
        let icon_path = self.form.icon_path.clone();

        thread::spawn(move || {
            let res = build_shortcut_apk(id, spec, icon_path, tx.clone());
            let _ = tx.send(BuildResult::Finished { id, result: res });
        });

        let _ = self.save_state();
    }

    fn restart_build(&mut self, spec: ShortcutSpec) {
        let id = Uuid::new_v4();

        let mut item = BuildItem::new(id, spec.clone());
        item.status = BuildStatus::Building;
        item.log = "Rebuilding...".into();
        self.builds.insert(0, item);

        let tx = self.tx.clone();
        let icon_path = None::<PathBuf>;

        thread::spawn(move || {
            let res = build_shortcut_apk(id, spec, icon_path, tx.clone());
            let _ = tx.send(BuildResult::Finished { id, result: res });
        });

        let _ = self.save_state();
    }

    fn start_adb_install(&mut self, id: Uuid, apk_path: PathBuf) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = adb_install(&apk_path, |line| {
                let _ = tx.send(BuildResult::Log { id, line });
            });
            let final_line = match res {
                Ok(_) => "adb install: success".to_string(),
                Err(e) => format!("adb install: error: {:#}", e),
            };
            let _ = tx.send(BuildResult::Log {
                id,
                line: final_line,
            });
        });
    }

    fn start_adb_uninstall(&mut self, id: Uuid, package: String) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = adb_uninstall(&package, |line| {
                let _ = tx.send(BuildResult::Log { id, line });
            });
            let final_line = match res {
                Ok(_) => "adb uninstall: success".to_string(),
                Err(e) => format!("adb uninstall: error: {:#}", e),
            };
            let _ = tx.send(BuildResult::Log {
                id,
                line: final_line,
            });
        });
    }

    fn start_adb_launch(&mut self, id: Uuid, package: String) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = adb_launch_monkey(&package, |line| {
                let _ = tx.send(BuildResult::Log { id, line });
            });
            let final_line = match res {
                Ok(_) => "adb launch: invoked monkey".to_string(),
                Err(e) => format!("adb launch: error: {:#}", e),
            };
            let _ = tx.send(BuildResult::Log {
                id,
                line: final_line,
            });
        });
    }
}

impl App for ApkGenApp {
    fn update(&mut self, ctx: &EguiContext, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            self.ui_env_bar(ui);
        });

        egui::SidePanel::left("left_panel")
            .resizable(true)
            .default_width(460.0)
            .show(ctx, |ui| {
                self.ui_form(ui, ctx);
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.ui_builds(ui);
        });
    }

    fn on_exit(&mut self) {
        let _ = self.save_state();
    }
}

/* ---------- Data ---------- */

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ShortcutSpec {
    base_package: String,
    package_suffix: String,
    app_name: String,
    deeplink: String,
    target_package: String,
    version_code: i32,
    version_name: String,
    banner_url: String,
    created_at: DateTime<Local>,
}

impl ShortcutSpec {
    fn package_name(&self) -> String {
        let base = self.base_package.trim().trim_end_matches('.');
        let suffix = self
            .package_suffix
            .trim()
            .replace([' ', '/', '\\'], "")
            .trim_start_matches('.')
            .to_string();
        if suffix.is_empty() {
            base.to_string()
        } else {
            format!("{base}.{suffix}")
        }
    }
}

#[derive(Clone)]
struct ShortcutForm {
    base_package: String,
    package_suffix: String,
    app_name: String,
    deeplink: String,
    target_package: String,
    version_code: i32,
    version_name: String,
    banner_url: String,
    icon_path: Option<PathBuf>,
    icon_texture: Option<TextureHandle>,
    icon_error: Option<String>,
    suffix_user_edited: bool,
}

impl Default for ShortcutForm {
    fn default() -> Self {
        Self {
            base_package: "tv.shortcut".into(),
            package_suffix: "".into(),
            app_name: "".into(),
            deeplink: "".into(),
            target_package: "".into(),
            version_code: 1,
            version_name: "1.0.0".into(),
            banner_url: "".into(),
            icon_path: None,
            icon_texture: None,
            icon_error: None,
            suffix_user_edited: false,
        }
    }
}

impl ShortcutForm {
    fn is_valid(&self) -> bool {
        !self.app_name.trim().is_empty()
            && !self.deeplink.trim().is_empty()
            && !self.base_package.trim().is_empty()
    }

    fn validation_error_message(&self) -> Option<String> {
        if self.app_name.trim().is_empty() {
            return Some("App name is required".into());
        }
        if self.deeplink.trim().is_empty() {
            return Some("Deep link URL is required".into());
        }
        if self.base_package.trim().is_empty() {
            return Some("Base package is required".into());
        }
        None
    }

    fn to_spec(&self) -> ShortcutSpec {
        ShortcutSpec {
            base_package: self.base_package.trim().to_string(),
            package_suffix: self.package_suffix.trim().to_string(),
            app_name: self.app_name.trim().to_string(),
            deeplink: self.deeplink.trim().to_string(),
            target_package: self.target_package.trim().to_string(),
            version_code: self.version_code.max(1),
            version_name: self.version_name.trim().to_string(),
            banner_url: self.banner_url.trim().to_string(),
            created_at: Local::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BuildItem {
    id: Uuid,
    spec: ShortcutSpec,
    status: BuildStatus,
    output_apk: Option<PathBuf>,
    log: String,
    created_at: DateTime<Local>,
}

impl BuildItem {
    fn new(id: Uuid, spec: ShortcutSpec) -> Self {
        Self {
            id,
            spec,
            status: BuildStatus::Queued,
            output_apk: None,
            log: String::new(),
            created_at: Local::now(),
        }
    }

    fn output_dir(&self) -> Option<PathBuf> {
        app_data_dir().map(|d| d.join("builds").join(self.spec.package_name()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
enum BuildStatus {
    Queued,
    Building,
    Built,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedState {
    builds: Vec<BuildItem>,
    base_package: Option<String>,
}

#[derive(Debug)]
enum BuildResult {
    Finished {
        id: Uuid,
        result: Result<(PathBuf, String)>,
    },
    Log {
        id: Uuid,
        line: String,
    },
}

/* ---------- Env ---------- */

#[derive(Debug, Clone)]
struct EnvStatus {
    adb_path: Option<PathBuf>,
    java_found: bool,
    android_sdk_root: Option<PathBuf>,
}

impl EnvStatus {
    fn gather() -> Self {
        let adb_path = which("adb").ok();
        let java_found = which("java").is_ok();
        let android_sdk_root = std::env::var_os("ANDROID_SDK_ROOT")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("ANDROID_HOME").map(PathBuf::from));

        Self {
            adb_path,
            java_found,
            android_sdk_root,
        }
    }
}

/* ---------- Builder ---------- */

fn build_shortcut_apk(
    id: Uuid,
    spec: ShortcutSpec,
    icon_path: Option<PathBuf>,
    tx: mpsc::Sender<BuildResult>,
) -> Result<(PathBuf, String)> {
    let mut log = String::new();
    let mut logln = |s: &str| {
        if !log.is_empty() {
            log.push('\n');
        }
        log.push_str(s);
        let _ = tx.send(BuildResult::Log {
            id,
            line: s.to_string(),
        });
    };

    logln(&format!(
        "Build started at {}",
        Local::now().format("%Y-%m-%d %H:%M:%S")
    ));
    logln(&format!("App: {}", spec.app_name));
    logln(&format!("Package: {}", spec.package_name()));
    logln(&format!("Deep link: {}", spec.deeplink));
    if !spec.target_package.is_empty() {
        logln(&format!("Force package: {}", spec.target_package));
    }
    if let Some(icon) = &icon_path {
        logln(&format!(
            "Using banner/icon file: {}",
            icon.to_string_lossy()
        ));
    } else if !spec.banner_url.is_empty() {
        logln(&format!("Using banner URL: {}", spec.banner_url));
    } else {
        logln("No banner provided; will write placeholder.");
    }

    let base_dir = app_data_dir().context("Unable to resolve app data directory")?;
    let builds_dir = base_dir.join("builds").join(spec.package_name());
    fs::create_dir_all(&builds_dir).context("Failed to create builds directory")?;
    logln(&format!(
        "Build output directory: {}",
        builds_dir.to_string_lossy()
    ));

    let template_dir = find_template_dir().context("Android template directory not found")?;
    logln(&format!(
        "Using template directory: {}",
        template_dir.to_string_lossy()
    ));

    // Work dir, copy template into work dir
    let work_dir = builds_dir.join(format!("work-{}", Uuid::new_v4()));
    if work_dir.exists() {
        fs::remove_dir_all(&work_dir).ok();
    }
    fs::create_dir_all(&work_dir).context("Failed to create work directory")?;
    logln(&format!(
        "Working directory: {}",
        work_dir.to_string_lossy()
    ));

    let mut copy_opts = CopyOptions::new();
    copy_opts.overwrite = true;
    copy_opts.copy_inside = true;
    fs_extra::dir::copy(&template_dir, &work_dir, &copy_opts).with_context(|| {
        format!(
            "Failed to copy template from {}",
            template_dir.to_string_lossy()
        )
    })?;
    logln("Template copied.");

    // Detect Android project root under work_dir
    let project_root =
        resolve_project_root(&work_dir).context("Android template 'app/build.gradle' not found")?;
    logln(&format!(
        "Gradle project root: {}",
        project_root.to_string_lossy()
    ));

    // Replace placeholders
    let replacements: [(&str, String); 6] = [
        ("{PACKAGE_NAME}", spec.package_name()),
        ("{APP_NAME}", spec.app_name.clone()),
        ("{VERSION_CODE}", spec.version_code.to_string()),
        ("{VERSION_NAME}", spec.version_name.clone()),
        ("{DEEPLINK}", spec.deeplink.clone()),
        ("{TARGET_PACKAGE}", spec.target_package.clone()),
    ];
    let replace_in = |p: &Path| -> Result<()> {
        let mut s = fs::read_to_string(p)
            .with_context(|| format!("Failed to read {}", p.to_string_lossy()))?;
        for (k, v) in &replacements {
            s = s.replace(k, v);
        }
        fs::write(p, s).with_context(|| format!("Failed to write {}", p.to_string_lossy()))
    };
    replace_in(&project_root.join("app/build.gradle"))?;
    replace_in(&project_root.join("app/src/main/AndroidManifest.xml"))?;
    replace_in(&project_root.join("app/src/main/res/values/strings.xml"))?;

    // Adjust Kotlin package path + declaration
    let java_root = project_root.join("app/src/main/java");
    let templ_pkg_dir = java_root.join(["com", "template", "shortcut"].iter().collect::<PathBuf>());
    let src_activity = templ_pkg_dir.join("MainActivity.kt");
    if !src_activity.exists() {
        return Err(anyhow!(
            "Template MainActivity.kt not found at {}",
            src_activity.to_string_lossy()
        ));
    }
    let mut src_content = fs::read_to_string(&src_activity)
        .context("Failed to read MainActivity.kt for package replacement")?;
    src_content = src_content.replace(
        "package com.template.shortcut",
        &format!("package {}", spec.package_name()),
    );
    fs::write(&src_activity, &src_content).context("Failed to update MainActivity.kt")?;

    let pkg_name = spec.package_name();
    let pkg_parts: Vec<&str> = pkg_name.split('.').collect();
    let target_pkg_dir = pkg_parts
        .iter()
        .fold(java_root.clone(), |acc, part| acc.join(part));
    fs::create_dir_all(&target_pkg_dir)
        .context("Failed to create target Java package directory")?;
    let target_activity = target_pkg_dir.join("MainActivity.kt");
    fs::rename(&src_activity, &target_activity).context("Failed to relocate MainActivity.kt")?;

    // Write banner
    let banner_dest = project_root.join("app/src/main/res/drawable/tv_banner.png");
    fs::create_dir_all(banner_dest.parent().unwrap()).ok();
    let write_banner_png = |rgba: image::ImageBuffer<image::Rgba<u8>, Vec<u8>>| -> Result<()> {
        let img = image::DynamicImage::ImageRgba8(rgba);
        img.save(&banner_dest)
            .with_context(|| format!("Failed to save banner to {}", banner_dest.to_string_lossy()))
    };

    if let Some(p) = &icon_path {
        let bytes = fs::read(p)
            .with_context(|| format!("Failed to read banner file {}", p.to_string_lossy()))?;
        let img = image::load_from_memory(&bytes).context("Failed to decode banner image")?;
        let rgba = cover_320x180(img);
        write_banner_png(rgba)?;
        logln(&format!(
            "Banner written from file: {}",
            p.to_string_lossy()
        ));
    } else if !spec.banner_url.trim().is_empty() {
        match reqwest_blocking::get(&spec.banner_url) {
            Ok(resp) if resp.status().is_success() => {
                let bytes = resp.bytes().context("Failed to read banner URL body")?;
                let img = image::load_from_memory(&bytes)
                    .context("Failed to decode banner image from URL")?;
                let rgba = cover_320x180(img);
                write_banner_png(rgba)?;
                logln(&format!("Banner fetched from URL: {}", spec.banner_url));
            }
            Ok(resp) => {
                logln(&format!("Banner URL HTTP error {}", resp.status()));
                let rgba = image::ImageBuffer::from_pixel(320, 180, image::Rgba([30, 30, 30, 255]));
                write_banner_png(rgba)?;
            }
            Err(e) => {
                logln(&format!("Banner URL fetch failed: {e:#}"));
                let rgba = image::ImageBuffer::from_pixel(320, 180, image::Rgba([30, 30, 30, 255]));
                write_banner_png(rgba)?;
            }
        }
    } else {
        let rgba = image::ImageBuffer::from_pixel(320, 180, image::Rgba([30, 30, 30, 255]));
        write_banner_png(rgba)?;
        logln("No banner provided; wrote placeholder.");
    }

    let gradlew = if cfg!(target_os = "windows") {
        project_root.join("gradlew.bat")
    } else {
        project_root.join("gradlew")
    };

    let wrapper_jar = project_root
        .join("gradle")
        .join("wrapper")
        .join("gradle-wrapper.jar");

    // Prefer using the wrapper. If missing, or if system Gradle is 9+, generate wrapper 8.7 then use it.
    let sys_gradle = which("gradle").ok();

    // Determine if we must (re)generate wrapper
    let mut need_generate_wrapper = !wrapper_jar.exists();
    if let Some(ref g) = sys_gradle {
        if let Ok(ver_out) = std::process::Command::new(g).arg("-v").output() {
            let joined = format!(
                "{}{}",
                String::from_utf8_lossy(&ver_out.stdout),
                String::from_utf8_lossy(&ver_out.stderr)
            );
            if joined.contains("Gradle 9") || joined.contains("Gradle 10") {
                need_generate_wrapper = true;
                logln("System Gradle >= 9 detected; will generate Gradle wrapper 8.7 and use it for the build.");
            }
        }
    }

    if need_generate_wrapper {
        if let Some(gradle) = sys_gradle.clone() {
            logln("Generating Gradle wrapper 8.7 via system Gradle...");
            let mut wcmd = std::process::Command::new(gradle);
            wcmd.current_dir(&project_root)
                .args(["wrapper", "--gradle-version", "8.7"]);

            // Ensure wrapper generation uses a valid JDK (17+) similar to the main build
            {
                let mut chosen: Option<PathBuf> = None;
                let current_java_home = std::env::var_os("JAVA_HOME").map(PathBuf::from);
                if let Some(jh) = &current_java_home {
                    if !is_valid_jdk_home(jh) {
                        chosen = choose_java_home_17();
                    }
                } else {
                    chosen = choose_java_home_17();
                }

                if let Some(jh) = chosen {
                    wcmd.env("JAVA_HOME", &jh);
                    let mut new_path = jh.join("bin").to_string_lossy().to_string();
                    if let Ok(old_path) = std::env::var("PATH") {
                        if cfg!(target_os = "windows") {
                            new_path.push(';');
                        } else {
                            new_path.push(':');
                        }
                        new_path.push_str(&old_path);
                    }
                    wcmd.env("PATH", new_path);
                    logln(&format!(
                        "Selected JAVA_HOME for wrapper={}",
                        jh.to_string_lossy()
                    ));
                    let java_name = if cfg!(target_os = "windows") {
                        "java.exe"
                    } else {
                        "java"
                    };
                    let java_bin = jh.join("bin").join(java_name);
                    if let Some(ver) = java_version_output(&java_bin) {
                        logln(&format!("java -version (wrapper):\n{}", ver));
                    } else {
                        logln("java -version (wrapper): <unavailable>");
                    }
                } else if let Some(jh) = current_java_home {
                    if is_valid_jdk_home(&jh) {
                        logln(&format!(
                            "Using existing JAVA_HOME for wrapper={}",
                            jh.to_string_lossy()
                        ));
                        let java_name = if cfg!(target_os = "windows") {
                            "java.exe"
                        } else {
                            "java"
                        };
                        let java_bin = jh.join("bin").join(java_name);
                        if let Some(ver) = java_version_output(&java_bin) {
                            logln(&format!("java -version (wrapper):\n{}", ver));
                        } else {
                            logln("java -version (wrapper): <unavailable>");
                        }
                    } else {
                        logln(&format!(
                            "Ignoring invalid/outdated JAVA_HOME={} for wrapper generation, relying on a discoverable JDK 17+",
                            jh.to_string_lossy()
                        ));
                        wcmd.env_remove("JAVA_HOME");
                    }
                } else {
                    logln("JAVA_HOME not set for wrapper; relying on discoverable/system JDK");
                }
            }

            let out = wcmd.output().context("Failed to run 'gradle wrapper'")?;
            let so = String::from_utf8_lossy(&out.stdout);
            let se = String::from_utf8_lossy(&out.stderr);
            if !so.is_empty() {
                logln("----- gradle wrapper STDOUT -----");
                for line in so.lines() {
                    logln(line);
                }
            }
            if !se.is_empty() {
                logln("----- gradle wrapper STDERR -----");
                for line in se.lines() {
                    logln(line);
                }
            }
            if !out.status.success() {
                return Err(anyhow!(
                    "'gradle wrapper' failed with status {:?}",
                    out.status.code()
                ));
            }
        } else {
            return Err(anyhow!(
                "System Gradle not found to generate wrapper 8.7. Install Gradle or add gradle/wrapper/gradle-wrapper.jar."
            ));
        }
    }

    // Ensure wrapper is executable on *nix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        if let Ok(md) = fs::metadata(&gradlew) {
            let mut perm = md.permissions();

            perm.set_mode(0o755);

            let _ = fs::set_permissions(&gradlew, perm);
        }
    }

    // Always run with the wrapper now
    let mut cmd = std::process::Command::new(&gradlew);

    cmd.current_dir(&project_root)
        .args(["assembleDebug", "--stacktrace", "--info"]);

    // Ensure JAVA_HOME points to a JDK 17+; try to auto-select if current is a JRE or missing
    {
        let mut chosen: Option<PathBuf> = None;
        // If existing JAVA_HOME seems invalid (e.g., points to a JRE), try to pick a better one
        let current_java_home = std::env::var_os("JAVA_HOME").map(PathBuf::from);
        if let Some(jh) = &current_java_home {
            if !is_valid_jdk_home(jh) {
                chosen = choose_java_home_17();
            }
        } else {
            chosen = choose_java_home_17();
        }

        if let Some(jh) = chosen {
            // Set JAVA_HOME for this Gradle invocation
            cmd.env("JAVA_HOME", &jh);
            // Prepend bin to PATH for good measure
            let mut new_path = jh.join("bin").to_string_lossy().to_string();
            if let Ok(old_path) = std::env::var("PATH") {
                if cfg!(target_os = "windows") {
                    new_path.push(';');
                } else {
                    new_path.push(':');
                }
                new_path.push_str(&old_path);
            }
            cmd.env("PATH", new_path);
            logln(&format!("Selected JAVA_HOME={}", jh.to_string_lossy()));

            // Log `java -version` from the selected home
            let java_name = if cfg!(target_os = "windows") {
                "java.exe"
            } else {
                "java"
            };
            let java_bin = jh.join("bin").join(java_name);
            if let Some(ver) = java_version_output(&java_bin) {
                logln(&format!("java -version:\n{}", ver));
            } else {
                logln("java -version: <unavailable>");
            }
        } else if let Some(jh) = current_java_home {
            // If current JAVA_HOME is a valid JDK >=17, keep it; otherwise, clear it so Gradle toolchains can take over.
            if is_valid_jdk_home(&jh) {
                logln(&format!(
                    "Using existing JAVA_HOME={}",
                    jh.to_string_lossy()
                ));

                let java_name = if cfg!(target_os = "windows") {
                    "java.exe"
                } else {
                    "java"
                };

                let java_bin = jh.join("bin").join(java_name);

                if let Some(ver) = java_version_output(&java_bin) {
                    logln(&format!("java -version:\n{}", ver));
                } else {
                    logln("java -version: <unavailable>");
                }
            } else {
                logln(&format!(
                            "Ignoring invalid/outdated JAVA_HOME={}, relying on Gradle toolchains or discovered JDK 17+",
                            jh.to_string_lossy()
                        ));
                // Remove JAVA_HOME for this Gradle invocation to avoid wrapper rejecting an invalid JRE.
                cmd.env_remove("JAVA_HOME");
            }
        } else {
            logln("JAVA_HOME not set; relying on Gradle toolchains or system java");
        }
    }

    // Log the environment and command
    logln(&format!("Gradle cwd: {}", project_root.to_string_lossy()));
    {
        let program = cmd.get_program().to_string_lossy().to_string();

        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();

        logln(&format!("Gradle cmd: {} {}", program, args.join(" ")));

        if let Ok(v) = std::env::var("ANDROID_SDK_ROOT") {
            logln(&format!("env ANDROID_SDK_ROOT={}", v));
        }

        if let Ok(v) = std::env::var("ANDROID_HOME") {
            logln(&format!("env ANDROID_HOME={}", v));
        }

        if let Ok(v) = std::env::var("JAVA_HOME") {
            logln(&format!("env JAVA_HOME={}", v));
        }
    }

    // Capture output fully to make failures obvious
    let output = cmd.output().context("Failed to run Gradle build")?;
    let out_str = String::from_utf8_lossy(&output.stdout);
    let err_str = String::from_utf8_lossy(&output.stderr);

    if output.status.success() {
        if !out_str.is_empty() {
            logln("----- Gradle STDOUT -----");
            for line in out_str.lines() {
                logln(line);
            }
        }
        if !err_str.is_empty() {
            logln("----- Gradle STDERR -----");
            for line in err_str.lines() {
                logln(line);
            }
        }
    } else {
        logln("===== GRADLE BUILD FAILED =====");
        logln(&format!("exit code: {:?}", output.status.code()));
        logln("----- Gradle STDOUT -----");
        if out_str.is_empty() {
            logln("<empty>");
        } else {
            for line in out_str.lines() {
                logln(line);
            }
        }
        logln("----- Gradle STDERR -----");
        if err_str.is_empty() {
            logln("<empty>");
        } else {
            for line in err_str.lines() {
                logln(line);
            }
        }
        return Err(anyhow!(
            "Gradle build failed with status {:?}",
            output.status.code()
        ));
    }

    // Collect final APK
    let built_apk = project_root
        .join("app")
        .join("build")
        .join("outputs")
        .join("apk")
        .join("debug")
        .join("app-debug.apk");
    if !built_apk.exists() {
        return Err(anyhow!(
            "Built APK not found at {}",
            built_apk.to_string_lossy()
        ));
    }

    let apk_name = format!(
        "{}-{}-{}.apk",
        slug(&spec.app_name),
        spec.version_name.replace('.', "_"),
        spec.version_code
    );
    let final_apk = builds_dir.join(apk_name);
    fs::copy(&built_apk, &final_apk)
        .with_context(|| format!("Failed to copy APK to {}", final_apk.to_string_lossy()))?;
    logln(&format!("APK ready: {}", final_apk.to_string_lossy()));

    Ok((final_apk, log))
}

/* ---------- Helpers ---------- */

fn parse_java_major(s: &str) -> Option<u32> {
    // Parse from `java -version` output.
    // Examples:
    //   openjdk version "1.8.0_382"  -> 8
    //   openjdk version "17.0.9"     -> 17
    let ver_token = s.split('"').nth(1).unwrap_or("").trim();
    if ver_token.is_empty() {
        return None;
    }
    let mut parts = ver_token.split('.');
    let first = parts.next().unwrap_or("");
    if first == "1" {
        // Legacy "1.x.y" format -> major version is the second component
        let second = parts.next().unwrap_or("");
        second.parse::<u32>().ok()
    } else {
        first.parse::<u32>().ok()
    }
}

fn is_valid_jdk_home(p: &Path) -> bool {
    let bin = p.join("bin");

    let java = if cfg!(target_os = "windows") {
        bin.join("java.exe")
    } else {
        bin.join("java")
    };

    let javac = if cfg!(target_os = "windows") {
        bin.join("javac.exe")
    } else {
        bin.join("javac")
    };
    // Must have both java and javac
    if !java.exists() || !javac.exists() {
        return false;
    }
    // Require Java >= 17
    if let Some(ver_out) = java_version_output(&java) {
        if let Some(maj) = parse_java_major(&ver_out) {
            return maj >= 17;
        }
    }
    false
}

fn choose_java_home_17() -> Option<PathBuf> {
    // 1) Prefer environment-provided JDK 17
    if let Some(v) = std::env::var_os("JAVA_HOME_17_X64") {
        let jh = PathBuf::from(v);
        if is_valid_jdk_home(&jh) {
            return Some(jh);
        }
    }
    // 2) If JAVA_HOME looks valid already, keep it
    if let Some(v) = std::env::var_os("JAVA_HOME") {
        let jh = PathBuf::from(v);
        if is_valid_jdk_home(&jh) {
            return Some(jh);
        }
    }
    // 3) Scan common Windows install locations (best effort)
    #[cfg(target_os = "windows")]
    {
        let candidates_roots: Vec<PathBuf> = vec![
            std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files")),
            std::env::var_os("ProgramFiles(x86)")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)")),
        ];

        let suffixes = [
            "Eclipse Adoptium",
            "Microsoft",
            "Java",
            "Zulu",
            "Amazon Corretto",
            "BellSoft",
        ];

        for root in candidates_roots {
            for vendor in &suffixes {
                let vendor_dir = root.join(vendor);
                if !vendor_dir.exists() {
                    continue;
                }
                if let Ok(read) = fs::read_dir(&vendor_dir) {
                    for entry in read.flatten() {
                        let path = entry.path();
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        // Heuristic: look for "jdk" and "17"
                        if name.to_ascii_lowercase().contains("jdk")
                            && name.contains("17")
                            && is_valid_jdk_home(&path)
                        {
                            return Some(path);
                        }
                    }
                }
            }
            // Also scan root\Java\jdk-17*
            let java_dir = root.join("Java");
            if java_dir.exists() {
                if let Ok(read) = fs::read_dir(&java_dir) {
                    for entry in read.flatten() {
                        let path = entry.path();
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        if name.to_ascii_lowercase().contains("jdk")
                            && name.contains("17")
                            && is_valid_jdk_home(&path)
                        {
                            return Some(path);
                        }
                    }
                }
            }
        }
    }
    // 4) On non-Windows, we rely on JAVA_HOME or system toolchains
    None
}

fn java_version_output(java_bin: &Path) -> Option<String> {
    use std::process::Command;
    let out = Command::new(java_bin).arg("-version").output().ok()?;
    let mut s = String::new();
    // java -version usually prints on stderr
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let out_s = String::from_utf8_lossy(&out.stdout).to_string();
    if !err.trim().is_empty() {
        s.push_str(&err);
    }
    if !out_s.trim().is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&out_s);
    }
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn resolve_project_root(work_dir: &Path) -> Result<PathBuf> {
    let direct = work_dir.join("app").join("build.gradle");
    if direct.exists() {
        return Ok(work_dir.to_path_buf());
    }
    for entry in WalkDir::new(work_dir).max_depth(4) {
        let entry = entry?;
        if entry.file_type().is_dir() && entry.file_name() == "app" {
            let gradle = entry.path().join("build.gradle");
            if gradle.exists() {
                if let Some(root) = entry.path().parent() {
                    return Ok(root.to_path_buf());
                }
            }
        }
    }
    Err(anyhow!(
        "Android template 'app/build.gradle' not found under {}",
        work_dir.to_string_lossy()
    ))
}

fn find_template_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        // Same dir as exe: .../android_template
        if let Some(dir) = exe.parent().map(|p| p.join("android_template")) {
            if dir.exists() {
                return Some(dir);
            }
        }
        // Dev layout: project_root/android_template
        if let Some(parent) = exe.parent().and_then(|p| p.parent()) {
            let dev_dir = parent.join("android_template");
            if dev_dir.exists() {
                return Some(dev_dir);
            }
        }
    }
    // CWD fallback
    let cwd = std::env::current_dir().ok()?;
    let dir = cwd.join("android_template");
    if dir.exists() {
        Some(dir)
    } else {
        None
    }
}

/* ---------- ADB ---------- */

fn adb_install(apk_path: &Path, mut log: impl FnMut(String)) -> Result<()> {
    let adb = which("adb").context("adb not found in PATH")?;
    log(format!("adb: {}", adb.to_string_lossy()));
    log(format!("Installing: {}", apk_path.to_string_lossy()));

    let output = std::process::Command::new(adb)
        .arg("install")
        .arg("-r")
        .arg(apk_path)
        .output()
        .context("failed to spawn adb install")?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !stdout.trim().is_empty() {
        log(format!("stdout:\n{}", stdout.trim()));
    }
    if !stderr.trim().is_empty() {
        log(format!("stderr:\n{}", stderr.trim()));
    }

    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "adb install failed with code {:?}",
            output.status.code()
        ))
    }
}

fn adb_uninstall(package: &str, mut log: impl FnMut(String)) -> Result<()> {
    let adb = which("adb").context("adb not found in PATH")?;
    log(format!("adb: {}", adb.to_string_lossy()));
    log(format!("Uninstalling: {package}"));

    let output = std::process::Command::new(adb)
        .arg("uninstall")
        .arg(package)
        .output()
        .context("failed to spawn adb uninstall")?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !stdout.trim().is_empty() {
        log(format!("stdout:\n{}", stdout.trim()));
    }
    if !stderr.trim().is_empty() {
        log(format!("stderr:\n{}", stderr.trim()));
    }

    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "adb uninstall failed with code {:?}",
            output.status.code()
        ))
    }
}

fn adb_launch_monkey(package: &str, mut log: impl FnMut(String)) -> Result<()> {
    let adb = which("adb").context("adb not found in PATH")?;
    log(format!("adb: {}", adb.to_string_lossy()));
    log(format!("Launching via monkey: {package}"));

    let output = std::process::Command::new(adb)
        .args([
            "shell",
            "monkey",
            "-p",
            package,
            "-c",
            "android.intent.category.LEANBACK_LAUNCHER",
            "1",
        ])
        .output()
        .context("failed to spawn adb monkey")?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !stdout.trim().is_empty() {
        log(format!("stdout:\n{}", stdout.trim()));
    }
    if !stderr.trim().is_empty() {
        log(format!("stderr:\n{}", stderr.trim()));
    }

    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "adb monkey failed with code {:?}",
            output.status.code()
        ))
    }
}

fn adb_test_view(url: &str, package: Option<&str>, mut log: impl FnMut(String)) -> Result<()> {
    let adb = which("adb").context("adb not found in PATH")?;
    log(format!("adb: {}", adb.to_string_lossy()));

    let mut cmd = std::process::Command::new(adb);
    cmd.arg("shell")
        .arg("am")
        .arg("start")
        .arg("-W")
        .arg("-a")
        .arg("android.intent.action.VIEW")
        .arg("-d")
        .arg(url);

    if let Some(pkg) = package {
        if !pkg.trim().is_empty() {
            cmd.arg("-p").arg(pkg);
            log(format!("Package hint: {}", pkg));
        }
    }

    // Prefer reusing an existing task/activity if the app supports it
    cmd.arg("--activity-single-top")
        .arg("--activity-reorder-to-front");

    let output = cmd.output().context("failed to spawn adb am start")?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !stdout.trim().is_empty() {
        log(format!("stdout:\n{}", stdout.trim()));
    }
    if !stderr.trim().is_empty() {
        log(format!("stderr:\n{}", stderr.trim()));
    }

    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "adb am start failed with code {:?}",
            output.status.code()
        ))
    }
}

/* ---------- Image / UI Utils ---------- */

fn app_data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "apkgen", "apkgen").map(|pd| PathBuf::from(pd.data_dir()))
}

fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() || ch == '-' || ch == '_' {
            if !out.ends_with('_') {
                out.push('_');
            }
        }
    }
    out.trim_matches('_').to_string()
}

fn cover_320x180(img: image::DynamicImage) -> image::ImageBuffer<image::Rgba<u8>, Vec<u8>> {
    let target_w: u32 = 320;
    let target_h: u32 = 180;
    let (w, h) = img.dimensions();
    let target_ratio = target_w as f32 / target_h as f32;
    let img_ratio = w as f32 / h as f32;

    let (scale_w, scale_h) = if img_ratio > target_ratio {
        let new_h = target_h;
        let new_w = ((new_h as f32) * img_ratio).round() as u32;
        (new_w, new_h)
    } else {
        let new_w = target_w;
        let new_h = ((new_w as f32) / img_ratio).round() as u32;
        (new_w, new_h)
    };

    let resized = img.resize_exact(scale_w, scale_h, FilterType::Lanczos3);
    let x = (scale_w.saturating_sub(target_w)) / 2;
    let y = (scale_h.saturating_sub(target_h)) / 2;
    let cropped = image::imageops::crop_imm(&resized, x, y, target_w, target_h).to_image();
    cropped
}

fn load_texture_from_path(ctx: &EguiContext, path: &Path) -> Result<TextureHandle> {
    let bytes =
        fs::read(path).with_context(|| format!("Failed to read image {}", path.display()))?;
    let img = image::load_from_memory(&bytes).context("Unsupported image or decode error")?;
    let rgba = cover_320x180(img);
    let size = [320usize, 180usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, &rgba);
    Ok(ctx.load_texture(
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("icon_preview"),
        color_image,
        egui::TextureOptions::default(),
    ))
}

fn load_texture_from_url(ctx: &EguiContext, url_str: &str) -> Result<TextureHandle> {
    let _ = Url::parse(url_str).context("Invalid URL")?;
    let resp = reqwest_blocking::get(url_str).context("Failed to request image")?;
    if !resp.status().is_success() {
        return Err(anyhow!("HTTP error {}", resp.status()));
    }
    let bytes = resp.bytes().context("Failed to read image body")?;
    let img = image::load_from_memory(&bytes).context("Unsupported image or decode error")?;
    let rgba = cover_320x180(img);
    let size = [320usize, 180usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, &rgba);
    Ok(ctx.load_texture(
        "icon_preview_url",
        color_image,
        egui::TextureOptions::default(),
    ))
}

#[cfg(target_os = "windows")]
fn open_in_file_explorer(path: &Path) {
    let _ = std::process::Command::new("explorer")
        .arg(path)
        .spawn()
        .map_err(|e| error!("explorer error: {:?}", e));
}

#[cfg(target_os = "macos")]
fn open_in_file_explorer(path: &Path) {
    let _ = std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map_err(|e| error!("open error: {:?}", e));
}

#[cfg(target_os = "linux")]
fn open_in_file_explorer(path: &Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map_err(|e| error!("xdg-open error: {:?}", e));
}

/* ---------- Tests ---------- */

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn template_layout_ok() {
        let tmpl = find_template_dir().expect("template dir not found");
        assert!(tmpl.join("app").join("build.gradle").exists());
        assert!(tmpl.join("settings.gradle").exists());
    }

    #[test]
    fn copy_and_resolve_root() {
        let tmpl = find_template_dir().expect("template dir not found");
        let td = tempdir().unwrap();
        let work = td.path().join("work");
        std::fs::create_dir_all(&work).unwrap();

        let mut opts = fs_extra::dir::CopyOptions::new();
        opts.overwrite = true;
        opts.copy_inside = true;
        fs_extra::dir::copy(&tmpl, &work, &opts).expect("copy template failed");

        let root = resolve_project_root(&work).expect("resolve project root failed");
        assert!(root.join("app").join("build.gradle").exists());
    }

    // Run manually: cargo test build_apk_end_to_end -- --ignored
    #[test]
    #[ignore]
    fn build_apk_end_to_end() {
        if which("gradle").is_err() && which("java").is_err() {
            eprintln!("Skipping: gradle/java not available");
            return;
        }
        let tmpl = find_template_dir().expect("template dir not found");
        assert!(tmpl.join("app").join("build.gradle").exists());

        let spec = ShortcutSpec {
            base_package: "tv.shortcut".into(),
            package_suffix: "testrun".into(),
            app_name: "TestRun".into(),
            deeplink: "https://example.com".into(),
            target_package: "".into(),
            version_code: 1,
            version_name: "1.0.0".into(),
            banner_url: "".into(),
            created_at: Local::now(),
        };
        let (tx, _rx) = std::sync::mpsc::channel();
        let res = build_shortcut_apk(Uuid::new_v4(), spec, None, tx);
        assert!(res.is_ok(), "apk build failed: {:?}", res.err());
        let (apk, _log) = res.unwrap();
        assert!(apk.exists(), "apk not found at {}", apk.display());
    }
}

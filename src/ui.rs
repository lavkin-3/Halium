use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::thread;

use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use rfd::FileDialog;

use crate::analyzer::{analyze_python_script, AnalysisResult};
use crate::builder::{
    find_python_executable, run_build_pipeline, split_dependencies, BuildControl, BuildOptions,
    BuildStep, LogMessage,
};
use crate::package_map::{is_known_package, package_hint, same_package};
use crate::process::hide_console;

struct AnalysisMessage {
    generation: u64,
    result: Result<AnalysisResult, String>,
}

pub struct Py2ExeApp {
    pub script_path: Option<PathBuf>,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub new_dep_input: String,
    pub is_gui: bool,
    pub icon_path: Option<PathBuf>,
    pub additional_data: Vec<PathBuf>,
    pub auto_build_on_drop: bool,

    pub is_analyzing: bool,
    pub is_building: bool,
    pub current_step: Option<BuildStep>,
    pub log_messages: Vec<LogMessage>,
    pub completed_exe: Option<PathBuf>,
    pub error_message: Option<String>,
    pub pending_unknown_confirmation: bool,

    rx_build: Option<Receiver<LogMessage>>,
    rx_analysis: Option<Receiver<AnalysisMessage>>,
    analysis_generation: u64,
    build_control: BuildControl,
}

impl Default for Py2ExeApp {
    fn default() -> Self {
        Self {
            script_path: None,
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            new_dep_input: String::new(),
            is_gui: false,
            icon_path: None,
            additional_data: Vec::new(),
            auto_build_on_drop: true,

            is_analyzing: false,
            is_building: false,
            current_step: None,
            log_messages: Vec::new(),
            completed_exe: None,
            error_message: None,
            pending_unknown_confirmation: false,

            rx_build: None,
            rx_analysis: None,
            analysis_generation: 0,
            build_control: BuildControl::default(),
        }
    }
}

impl Py2ExeApp {
    pub fn select_and_process_file(&mut self, path: PathBuf) {
        if self.is_building {
            self.error_message = Some("Дождитесь завершения текущей сборки.".to_string());
            return;
        }
        let is_python = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
        if !is_python {
            self.error_message = Some("Пожалуйста, выберите файл с расширением .py".to_string());
            return;
        }

        self.script_path = Some(path.clone());
        self.dependencies.clear();
        self.optional_dependencies.clear();
        self.is_gui = false;
        self.completed_exe = None;
        self.current_step = None;
        self.error_message = None;
        self.pending_unknown_confirmation = false;
        self.log_messages.clear();
        self.is_analyzing = true;
        self.analysis_generation = self.analysis_generation.wrapping_add(1);
        let generation = self.analysis_generation;

        let (tx, rx) = channel();
        self.rx_analysis = Some(rx);
        thread::spawn(move || {
            let result =
                find_python_executable().and_then(|python| analyze_python_script(&path, &python));
            let _ = tx.send(AnalysisMessage { generation, result });
        });
    }

    pub fn start_build(&mut self) {
        if self.is_building || self.is_analyzing {
            return;
        }
        if self.script_path.is_none() {
            self.error_message = Some("Сначала выберите .py файл".to_string());
            return;
        }
        if self.has_unknown_dependencies() {
            self.pending_unknown_confirmation = true;
            return;
        }
        self.start_build_now();
    }

    pub fn has_unknown_dependencies(&self) -> bool {
        self.dependencies.iter().any(|dep| !is_known_package(dep))
    }

    pub fn confirm_unknown_install(&mut self) {
        if !self.pending_unknown_confirmation || self.is_building {
            return;
        }
        self.pending_unknown_confirmation = false;
        self.start_build_now();
    }

    pub fn cancel_unknown_install(&mut self) {
        self.pending_unknown_confirmation = false;
    }

    pub fn cancel_build(&mut self) {
        if self.is_building {
            self.build_control.request_cancel();
        }
    }

    fn remove_dependency(&mut self, index: usize) {
        let removed = self.dependencies.remove(index);
        self.optional_dependencies
            .retain(|dep| !same_package(dep, &removed));
    }

    fn start_build_now(&mut self) {
        if self.is_building || self.is_analyzing {
            return;
        }
        let Some(script_path) = self.script_path.clone() else {
            self.error_message = Some("Сначала выберите .py файл".to_string());
            return;
        };
        self.pending_unknown_confirmation = false;
        self.is_building = true;
        self.completed_exe = None;
        self.error_message = None;
        self.log_messages.clear();
        self.current_step = Some(BuildStep::Analyzing);
        self.build_control = BuildControl::default();

        let (tx, rx) = channel();
        self.rx_build = Some(rx);

        let (dependencies, optional_dependencies) =
            split_dependencies(&self.dependencies, &self.optional_dependencies);
        let options = BuildOptions {
            script_path,
            dependencies,
            optional_dependencies,
            is_gui: self.is_gui,
            icon_path: self.icon_path.clone(),
            additional_data: self.additional_data.clone(),
            control: self.build_control.clone(),
        };
        thread::spawn(move || run_build_pipeline(options, tx));
    }

    fn check_analysis_progress(&mut self) {
        let (received, disconnected) = {
            let Some(rx) = self.rx_analysis.as_ref() else {
                return;
            };
            let mut received = None;
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(message) => {
                        received = Some(message);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            (received, disconnected)
        };

        if let Some(message) = received {
            if message.generation != self.analysis_generation {
                return;
            }
            self.rx_analysis = None;
            self.is_analyzing = false;
            match message.result {
                Ok(result) => {
                    self.dependencies = result.external_packages;
                    self.optional_dependencies = result.optional_packages;
                    self.is_gui = result.is_gui;
                    self.error_message = None;
                    if self.auto_build_on_drop {
                        self.start_build();
                    }
                }
                Err(error) => {
                    self.script_path = None;
                    self.dependencies.clear();
                    self.optional_dependencies.clear();
                    self.is_gui = false;
                    self.error_message = Some(format!("Ошибка анализа: {error}"));
                }
            }
        } else if disconnected && self.is_analyzing {
            self.rx_analysis = None;
            self.is_analyzing = false;
            self.error_message = Some("Фоновый поток анализа неожиданно завершился.".to_string());
        }
    }

    fn check_build_progress(&mut self) {
        let Some(rx) = &self.rx_build else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(msg) => {
                    if let Some(step) = &msg.step {
                        self.current_step = Some(step.clone());
                        match step {
                            BuildStep::Completed(exe_path) => {
                                self.is_building = false;
                                self.completed_exe = Some(exe_path.clone());
                                self.error_message = None;
                            }
                            BuildStep::Cancelled => {
                                self.is_building = false;
                                self.current_step = None;
                                self.error_message = None;
                            }
                            BuildStep::Failed(err) => {
                                self.is_building = false;
                                self.error_message = Some(err.clone());
                            }
                            _ => {}
                        }
                    }
                    self.log_messages.push(msg);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.is_building {
                        self.is_building = false;
                        self.error_message =
                            Some("Фоновый поток сборки неожиданно завершился.".to_string());
                    }
                    break;
                }
            }
        }
    }

    fn render_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header_panel").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading(
                    RichText::new("⚡ Halium AutoCompiler")
                        .color(Color32::from_rgb(90, 190, 255))
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut self.auto_build_on_drop, "Автосборка при Drop");
                });
            });
            ui.add_space(4.0);
        });
    }

    fn render_drop_zone(&mut self, ui: &mut egui::Ui) {
        let drop_zone_height = 100.0;
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), drop_zone_height),
            egui::Sense::click(),
        );
        let is_hovered = response.hovered();
        let bg_color = if is_hovered {
            Color32::from_rgb(35, 45, 60)
        } else {
            Color32::from_rgb(28, 30, 36)
        };
        let stroke_color = if is_hovered {
            Color32::from_rgb(90, 190, 255)
        } else {
            Color32::from_rgb(70, 75, 90)
        };
        ui.painter()
            .rect(rect, 8.0, bg_color, Stroke::new(1.5_f32, stroke_color));

        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(18.0);
                ui.label(
                    RichText::new("📥 Перетащите сюда ваш .py файл")
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(4.0);
                if ui.button("📁 Или выберите файл через диалог...").clicked()
                {
                    if let Some(file) = FileDialog::new()
                        .add_filter("Python Script", &["py"])
                        .pick_file()
                    {
                        self.select_and_process_file(file);
                    }
                }
            });
        });
    }

    fn render_progress(&mut self, ui: &mut egui::Ui) {
        if self.is_analyzing {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Анализ зависимостей...").strong());
            });
        }

        if self.is_building || self.completed_exe.is_some() || self.error_message.is_some() {
            ui.add_space(10.0);
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    let steps = [
                        ("1. Анализ", 0),
                        ("2. Создание venv", 1),
                        ("3. Зависимости", 2),
                        ("4. Компиляция", 3),
                        ("5. Готово", 4),
                    ];
                    let current_idx = match &self.current_step {
                        Some(BuildStep::Analyzing) => 0,
                        Some(BuildStep::CreatingVenv) => 1,
                        Some(BuildStep::InstallingDependencies) => 2,
                        Some(BuildStep::CompilingExe) => 3,
                        Some(BuildStep::CleaningUp) | Some(BuildStep::Completed(_)) => 4,
                        _ => -1,
                    };
                    for (title, idx) in steps {
                        let (color, is_current) = if current_idx == idx && self.is_building {
                            (Color32::from_rgb(90, 190, 255), true)
                        } else if current_idx > idx || self.completed_exe.is_some() {
                            (Color32::from_rgb(100, 220, 100), false)
                        } else {
                            (Color32::from_rgb(110, 110, 120), false)
                        };
                        let rich = if is_current {
                            RichText::new(title).color(color).strong()
                        } else {
                            RichText::new(title).color(color)
                        };
                        ui.label(rich);
                        if idx < 4 {
                            ui.label("➔");
                        }
                    }
                });
            });
        }

        if let Some(exe_path) = self.completed_exe.clone() {
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("🎉 Сборка завершена:")
                            .color(Color32::from_rgb(80, 230, 120))
                            .strong(),
                    );
                    let file_name = exe_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.label(file_name);
                    if ui.button("📂 Открыть папку с EXE").clicked() {
                        if let Some(parent) = exe_path.parent() {
                            let mut cmd = std::process::Command::new("explorer");
                            cmd.arg(parent);
                            hide_console(&mut cmd);
                            if let Err(e) = cmd.spawn() {
                                self.error_message = Some(format!("Не удалось открыть папку: {e}"));
                            }
                        }
                    }
                });
            });
        }

        if let Some(ref err) = self.error_message {
            ui.add_space(8.0);
            ui.colored_label(Color32::from_rgb(255, 90, 90), format!("❌ Ошибка: {err}"));
        }
    }

    fn render_options(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(
            &mut self.is_gui,
            "Режим оконного приложения (--noconsole / GUI)",
        );

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Иконка (.ico):");
            if let Some(ico) = self.icon_path.clone() {
                let name = ico
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ui.label(name);
                if ui.button("✖").clicked() {
                    self.icon_path = None;
                }
            } else if ui.button("Выбрать иконку...").clicked() {
                if let Some(ico) = FileDialog::new().add_filter("Icon", &["ico"]).pick_file() {
                    self.icon_path = Some(ico);
                }
            }
        });

        ui.add_space(6.0);
        ui.label("Дополнительные ресурсы (--add-data):");
        for (i, data) in self.additional_data.clone().iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("• {}", data.display()));
                if ui.button("Удалить").clicked() {
                    self.additional_data.remove(i);
                }
            });
        }
        ui.horizontal(|ui| {
            if ui.button("+ Добавить файл").clicked() {
                if let Some(files) = FileDialog::new().pick_files() {
                    self.additional_data.extend(files);
                }
            }
            if ui.button("+ Добавить папку").clicked() {
                if let Some(folder) = FileDialog::new().pick_folder() {
                    self.additional_data.push(folder);
                }
            }
        });
    }

    fn render_dependencies(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("Найденные зависимости PyPI:").strong());
        ui.horizontal_wrapped(|ui| {
            let mut to_remove = None;
            for (idx, dep) in self.dependencies.iter().enumerate() {
                let known = is_known_package(dep);
                let hint = package_hint(dep);
                let tag_text = if known {
                    format!("📦 {} ✖", dep)
                } else if let Some((_, package)) = hint {
                    format!("⚠ {} → вероятно, {} ✖", dep, package)
                } else {
                    format!("⚠ {} (не проверен) ✖", dep)
                };
                let color = if known {
                    Color32::from_rgb(180, 210, 255)
                } else {
                    Color32::from_rgb(255, 180, 80)
                };
                let response = ui.button(RichText::new(tag_text).color(color));
                let response = if known {
                    response
                } else if let Some((_, package)) = hint {
                    response.on_hover_text(format!(
                        "«{dep}» — имя импорта из package_map; вероятно, нужен пакет «{package}»."
                    ))
                } else {
                    response.on_hover_text(
                        "Пакет не найден в package_map / KNOWN_PACKAGES — проверьте имя перед установкой",
                    )
                };
                if response.clicked() {
                    to_remove = Some(idx);
                }
            }
            if let Some(idx) = to_remove {
                self.remove_dependency(idx);
            }
        });

        ui.horizontal(|ui| {
            let response = ui.text_edit_singleline(&mut self.new_dep_input);
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("+ Добавить пакет").clicked() || enter {
                let trimmed = self.new_dep_input.trim();
                let duplicate = self
                    .dependencies
                    .iter()
                    .any(|dep| dep.eq_ignore_ascii_case(trimmed));
                if !trimmed.is_empty() && !duplicate {
                    self.dependencies.push(trimmed.to_string());
                    self.new_dep_input.clear();
                }
            }
        });

        if let Some((import_name, package)) = package_hint(self.new_dep_input.trim()) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    Color32::from_rgb(255, 180, 80),
                    format!("⚠ «{import_name}» — имя импорта; вероятно, нужен пакет «{package}»."),
                );
                if ui.button(format!("Подставить {package}")).clicked() {
                    self.new_dep_input = package.to_string();
                }
            });
        }
    }

    fn render_build_controls(&mut self, ui: &mut egui::Ui) {
        let can_build = self.script_path.is_some() && !self.is_building && !self.is_analyzing;
        if self.is_building {
            ui.horizontal(|ui| {
                ui.label(RichText::new("⏳ Идет компиляция...").strong());
                if ui.button("⛔ Отменить").clicked() {
                    self.cancel_build();
                }
            });
            return;
        }
        let btn_text = if self.is_analyzing {
            "⏳ Анализ зависимостей..."
        } else {
            "🚀 Скомпилировать в .EXE"
        };
        ui.add_enabled_ui(can_build, |ui| {
            if ui
                .add_sized(
                    [ui.available_width(), 40.0],
                    egui::Button::new(RichText::new(btn_text).size(16.0).strong()),
                )
                .clicked()
            {
                self.start_build();
            }
        });
    }

    fn render_log(&self, ui: &mut egui::Ui) {
        ui.collapsing("📜 Лог выполнения сборки", |ui| {
            egui::ScrollArea::vertical()
                .max_height(250.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for log in &self.log_messages {
                        let color = if log.is_error {
                            Color32::from_rgb(255, 110, 110)
                        } else {
                            Color32::from_rgb(210, 215, 220)
                        };
                        ui.colored_label(color, &log.text);
                    }
                });
        });
    }

    fn render_confirmation(&mut self, ctx: &egui::Context) {
        if !self.pending_unknown_confirmation {
            return;
        }
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Подтверждение установки зависимостей")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("Будут установлены следующие пакеты:");
                ui.label(RichText::new("PyInstaller").strong());
                for dep in &self.dependencies {
                    let known = is_known_package(dep);
                    let hint = package_hint(dep);
                    let optional = self
                        .optional_dependencies
                        .iter()
                        .any(|item| same_package(item, dep));
                    let mut text = if known {
                        format!("📦 {dep}")
                    } else if let Some((_, package)) = hint {
                        format!("⚠ {dep} — не проверен; вероятно, нужен {package}")
                    } else {
                        format!("⚠ {dep} — не проверен (нет в известных списках)")
                    };
                    if optional {
                        text.push_str(" (опционально)");
                    }
                    let color = if known {
                        Color32::from_rgb(180, 210, 255)
                    } else {
                        Color32::from_rgb(255, 180, 80)
                    };
                    ui.colored_label(color, text);
                }
                ui.add_space(6.0);
                ui.label("Установка начнётся только после подтверждения.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("✅ Установить и собрать").clicked() {
                        confirm = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            self.confirm_unknown_install();
        } else if cancel {
            self.cancel_unknown_install();
        }
    }
}

impl eframe::App for Py2ExeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.check_analysis_progress();
        self.check_build_progress();
        if self.is_analyzing || self.is_building {
            ctx.request_repaint();
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.into_iter().find_map(|file| file.path) {
            self.select_and_process_file(path);
        }

        self.render_header(ctx);

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.render_drop_zone(ui);

                ui.add_space(10.0);
                if let Some(ref path) = self.script_path {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Выбранный скрипт:").strong());
                            ui.label(
                                RichText::new(path.to_string_lossy())
                                    .color(Color32::from_rgb(120, 220, 140)),
                            );
                        });
                    });
                }

                self.render_progress(ui);

                ui.add_space(10.0);
                ui.collapsing(
                    "⚙ Параметры сборки и зависимости",
                    |ui| {
                        self.render_options(ui);
                        self.render_dependencies(ui);
                    },
                );

                ui.add_space(10.0);
                self.render_build_controls(ui);

                ui.add_space(10.0);
                self.render_log(ui);
            });
        });

        self.render_confirmation(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_dependencies_wait_for_confirmation() {
        let mut app = Py2ExeApp::default();
        app.script_path = Some(PathBuf::from("halium_missing_script.py"));
        app.dependencies = vec![
            "Pillow".to_string(),
            "requests".to_string(),
            "numpy".to_string(),
        ];
        assert!(!app.has_unknown_dependencies());

        app.dependencies.push("telegram".to_string());
        assert!(app.has_unknown_dependencies());
        app.start_build();
        assert!(!app.is_building);
        assert!(app.pending_unknown_confirmation);
        assert!(app.rx_build.is_none());

        app.cancel_unknown_install();
        assert!(!app.pending_unknown_confirmation);
    }

    #[test]
    fn removing_a_dependency_removes_its_optional_copy() {
        let mut app = Py2ExeApp::default();
        app.dependencies = vec!["discord-py".to_string(), "requests".to_string()];
        app.optional_dependencies = vec!["discord.py".to_string()];
        app.remove_dependency(0);
        assert_eq!(app.dependencies, vec!["requests".to_string()]);
        assert!(app.optional_dependencies.is_empty());
    }

    #[test]
    fn analysis_ignores_stale_results_and_updates_dependencies() {
        if find_python_executable().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.py");
        let second = dir.path().join("second.py");
        std::fs::write(&first, "import requests\n").unwrap();
        std::fs::write(&second, "import numpy\n").unwrap();
        let mut app = Py2ExeApp::default();
        app.auto_build_on_drop = false;
        app.select_and_process_file(first);
        app.select_and_process_file(second.clone());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.is_analyzing && std::time::Instant::now() < deadline {
            app.check_analysis_progress();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.is_analyzing, "анализ не завершился");
        assert_eq!(app.dependencies, vec!["numpy".to_string()]);
        assert_eq!(app.script_path, Some(second));
        assert!(app.error_message.is_none());
    }
}

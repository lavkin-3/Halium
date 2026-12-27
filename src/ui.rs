use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::thread;

use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use rfd::FileDialog;

use crate::analyzer::analyze_python_script;
use crate::builder::{
    find_python_executable, run_build_pipeline, split_dependencies, BuildOptions, BuildStep,
    LogMessage,
};
use crate::package_map::{is_known_package, same_package};
use crate::process::hide_console;

pub struct Py2ExeApp {
    pub script_path: Option<PathBuf>,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub new_dep_input: String,
    pub is_gui: bool,
    pub icon_path: Option<PathBuf>,
    pub additional_data: Vec<PathBuf>,
    pub auto_build_on_drop: bool,

    pub is_building: bool,
    pub current_step: Option<BuildStep>,
    pub log_messages: Vec<LogMessage>,
    pub completed_exe: Option<PathBuf>,
    pub error_message: Option<String>,
    pub pending_unknown_confirmation: bool,

    rx_build: Option<Receiver<LogMessage>>,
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

            is_building: false,
            current_step: None,
            log_messages: Vec::new(),
            completed_exe: None,
            error_message: None,
            pending_unknown_confirmation: false,

            rx_build: None,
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

        self.script_path = None;
        self.dependencies.clear();
        self.optional_dependencies.clear();
        self.is_gui = false;
        self.completed_exe = None;
        self.current_step = None;
        self.error_message = None;
        self.pending_unknown_confirmation = false;
        self.log_messages.clear();

        let python = match find_python_executable() {
            Ok(path) => path,
            Err(e) => {
                self.error_message = Some(e);
                return;
            }
        };
        match analyze_python_script(&path, &python) {
            Ok(result) => {
                self.script_path = Some(path);
                self.dependencies = result.external_packages;
                self.optional_dependencies = result.optional_packages;
                self.is_gui = result.is_gui;
                if self.auto_build_on_drop {
                    self.start_build();
                }
            }
            Err(e) => self.error_message = Some(format!("Ошибка анализа: {e}")),
        }
    }

    pub fn start_build(&mut self) {
        if self.is_building {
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

    fn remove_dependency(&mut self, index: usize) {
        let removed = self.dependencies.remove(index);
        self.optional_dependencies
            .retain(|dep| !same_package(dep, &removed));
    }

    fn start_build_now(&mut self) {
        if self.is_building {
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
        };
        thread::spawn(move || run_build_pipeline(options, tx));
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
}

impl eframe::App for Py2ExeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.check_build_progress();
        if self.is_building {
            ctx.request_repaint();
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.into_iter().find_map(|file| file.path) {
            self.select_and_process_file(path);
        }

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

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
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

                if self.is_building || self.completed_exe.is_some() || self.error_message.is_some()
                {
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
                                let (color, is_current) = if current_idx == idx && self.is_building
                                {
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

                if let Some(ref exe_path) = self.completed_exe {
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
                                        self.error_message =
                                            Some(format!("Не удалось открыть папку: {e}"));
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

                ui.add_space(10.0);
                ui.collapsing(
                    "⚙ Параметры сборки и зависимости",
                    |ui| {
                        ui.checkbox(
                            &mut self.is_gui,
                            "Режим оконного приложения (--noconsole / GUI)",
                        );

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Иконка (.ico):");
                            if let Some(ref ico) = self.icon_path {
                                let name = ico
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                ui.label(name);
                                if ui.button("✖").clicked() {
                                    self.icon_path = None;
                                }
                            } else if ui.button("Выбрать иконку...").clicked() {
                                if let Some(ico) =
                                    FileDialog::new().add_filter("Icon", &["ico"]).pick_file()
                                {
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
                        if ui.button("+ Добавить файл/папку ресурсов").clicked()
                        {
                            if let Some(file) = FileDialog::new().pick_file() {
                                self.additional_data.push(file);
                            }
                        }

                        ui.add_space(8.0);
                        ui.label(RichText::new("Найденные зависимости PyPI:").strong());
                        ui.horizontal_wrapped(|ui| {
                            let mut to_remove = None;
                            for (idx, dep) in self.dependencies.iter().enumerate() {
                                let known = is_known_package(dep);
                                let tag_text = if known {
                                    format!("📦 {} ✖", dep)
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
                            let enter = response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
                    },
                );

                ui.add_space(10.0);
                let can_build = self.script_path.is_some() && !self.is_building;
                let btn_text = if self.is_building {
                    "⏳ Идет компиляция..."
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

                ui.add_space(10.0);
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
            });
        });

        if self.pending_unknown_confirmation {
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
                        let optional = self
                            .optional_dependencies
                            .iter()
                            .any(|item| same_package(item, dep));
                        let mut text = if known {
                            format!("📦 {dep}")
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

        app.dependencies.push("halium_unknown_ui_pkg".to_string());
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
}

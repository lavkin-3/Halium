use std::collections::{HashSet, VecDeque};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

use which::which;

use crate::package_map::COLLECT_ALL_MODULES;
use crate::process::hide_console;

#[derive(Debug, Clone)]
pub enum BuildStep {
    Analyzing,
    CreatingVenv,
    InstallingDependencies,
    CompilingExe,
    CleaningUp,
    Completed(PathBuf),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct LogMessage {
    pub step: Option<BuildStep>,
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub script_path: PathBuf,
    pub dependencies: Vec<String>,
    pub is_gui: bool,
    pub icon_path: Option<PathBuf>,
    pub additional_data: Vec<PathBuf>,
}

fn probe_python(exe: &Path, launcher: bool) -> Option<PathBuf> {
    const PROBE: &str = "import sys; print(sys.executable if sys.version_info >= (3, 10) else '')";
    let mut cmd = Command::new(exe);
    if launcher {
        cmd.arg("-3");
    }
    hide_console(&mut cmd);
    let output = cmd.args(["-c", PROBE]).stdin(Stdio::null()).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()?
            .trim(),
    );
    path.is_file().then_some(path)
}

fn add_python_dirs(root: &Path, candidates: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("python"))
        })
        .collect();
    dirs.sort();
    for dir in dirs {
        let exe = dir.join("python.exe");
        if exe.is_file() && !candidates.contains(&exe) {
            candidates.push(exe);
        }
    }
}

/// Ищет рабочий Python 3.10+ в PATH, через лаунчер `py` и в стандартных каталогах.
pub fn find_python_executable() -> Result<PathBuf, String> {
    let mut direct = Vec::new();
    for name in ["python", "python3"] {
        if let Ok(path) = which(name) {
            if !direct.contains(&path) {
                direct.push(path);
            }
        }
    }
    for candidate in direct {
        if let Some(python) = probe_python(&candidate, false) {
            return Ok(python);
        }
    }

    let mut launchers = Vec::new();
    if let Ok(path) = which("py") {
        launchers.push(path);
    }
    if let Ok(windir) = env::var("WINDIR") {
        let path = Path::new(&windir).join("py.exe");
        if path.is_file() && !launchers.contains(&path) {
            launchers.push(path);
        }
    }
    for launcher in launchers {
        if let Some(python) = probe_python(&launcher, true) {
            return Ok(python);
        }
    }

    let mut candidates = Vec::new();
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        let exe = base.join("Python").join("bin").join("python.exe");
        if exe.is_file() {
            candidates.push(exe);
        }
        add_python_dirs(&base.join("Programs").join("Python"), &mut candidates);
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(dir) = env::var(var) {
            add_python_dirs(Path::new(&dir), &mut candidates);
        }
    }
    if let Ok(drive) = env::var("SystemDrive") {
        add_python_dirs(Path::new(&format!("{drive}\\")), &mut candidates);
    }
    for candidate in candidates {
        if let Some(python) = probe_python(&candidate, false) {
            return Ok(python);
        }
    }

    Err("Python 3.10+ не найден. Установите Python или добавьте его в PATH.".to_string())
}

fn log(tx: &Sender<LogMessage>, text: impl Into<String>) {
    let _ = tx.send(LogMessage {
        step: None,
        text: text.into(),
        is_error: false,
    });
}

fn log_step(tx: &Sender<LogMessage>, step: BuildStep, text: impl Into<String>) {
    let _ = tx.send(LogMessage {
        step: Some(step),
        text: text.into(),
        is_error: false,
    });
}

/// Выполняет команду, транслирует stdout/stderr в UI и возвращает хвост stderr при ошибке.
fn run_command_streaming(
    mut cmd: Command,
    tx: &Sender<LogMessage>,
    error_prefix: &str,
) -> Result<(), String> {
    hide_console(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{error_prefix}: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let tx_out = tx.clone();
    let out_thread = std::thread::spawn(move || {
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines() {
                match line {
                    Ok(text) => {
                        let _ = tx_out.send(LogMessage {
                            step: None,
                            text,
                            is_error: false,
                        });
                    }
                    Err(e) => {
                        let _ = tx_out.send(LogMessage {
                            step: None,
                            text: format!("Ошибка чтения stdout: {e}"),
                            is_error: true,
                        });
                        break;
                    }
                }
            }
        }
    });

    let tx_err = tx.clone();
    let err_thread = std::thread::spawn(move || {
        let mut tail = VecDeque::new();
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines() {
                match line {
                    Ok(text) => {
                        let _ = tx_err.send(LogMessage {
                            step: None,
                            text: text.clone(),
                            is_error: false,
                        });
                        tail.push_back(text);
                        if tail.len() > 8 {
                            tail.pop_front();
                        }
                    }
                    Err(e) => {
                        let _ = tx_err.send(LogMessage {
                            step: None,
                            text: format!("Ошибка чтения stderr: {e}"),
                            is_error: true,
                        });
                        break;
                    }
                }
            }
        }
        tail
    });

    let status = child.wait();
    let _ = out_thread.join();
    let tail = err_thread.join().unwrap_or_default();
    let status =
        status.map_err(|e| format!("{error_prefix}: не удалось дождаться процесса: {e}"))?;
    if status.success() {
        return Ok(());
    }

    let code = status
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "неизвестен".to_string());
    let detail = tail.into_iter().collect::<Vec<_>>().join("\n");
    Err(if detail.is_empty() {
        format!("{error_prefix}: процесс завершился с кодом {code}")
    } else {
        format!("{error_prefix} (код {code}):\n{detail}")
    })
}

fn create_venv(
    python: &Path,
    uv: Option<&Path>,
    venv_dir: &Path,
    venv_python: &Path,
    tx: &Sender<LogMessage>,
) -> Result<(), String> {
    if let Some(uv) = uv {
        log(tx, "Создание venv через uv...");
        let mut cmd = Command::new(uv);
        cmd.arg("venv").arg("--python").arg(python).arg(venv_dir);
        match run_command_streaming(cmd, tx, "Сбой создания venv через uv") {
            Ok(()) if venv_python.is_file() => return Ok(()),
            Ok(()) => log(
                tx,
                "uv не создал интерпретатор venv — пробуем python -m venv.",
            ),
            Err(e) => log(
                tx,
                format!("uv не смог создать venv: {e}. Пробуем стандартный python -m venv."),
            ),
        }
        if venv_dir.exists() {
            let _ = fs::remove_dir_all(venv_dir);
        }
    }

    log(
        tx,
        format!("Создание venv через python -m venv ({})", python.display()),
    );
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-m", "venv"]).arg(venv_dir);
    run_command_streaming(cmd, tx, "Сбой создания venv через python")?;
    if !venv_python.is_file() {
        return Err(format!(
            "Интерпретатор venv не найден: {}",
            venv_python.display()
        ));
    }
    Ok(())
}

fn metadata_name(dep: &str) -> Option<&str> {
    let dep = dep.trim();
    if dep.is_empty()
        || dep.contains("://")
        || matches!(dep.chars().next(), Some('.' | '-' | '/' | '\\'))
    {
        return None;
    }
    let name = dep
        .split(|c: char| c.is_whitespace() || "<>=!~[;@".contains(c))
        .next()?;
    (!name.is_empty()).then_some(name)
}

fn same_package(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
        || left.to_ascii_lowercase().replace('_', "-")
            == right.to_ascii_lowercase().replace('_', "-")
}

fn collect_all_modules(dependencies: &[String]) -> Vec<&'static str> {
    COLLECT_ALL_MODULES
        .iter()
        .filter(|(_, package)| {
            dependencies
                .iter()
                .filter_map(|dep| metadata_name(dep))
                .any(|name| same_package(name, package))
        })
        .map(|(module, _)| *module)
        .collect()
}

fn build_script(options: BuildOptions, tx: &Sender<LogMessage>) -> Result<PathBuf, String> {
    let BuildOptions {
        script_path,
        dependencies,
        is_gui,
        icon_path,
        additional_data,
    } = options;

    let script_path = std::path::absolute(&script_path).map_err(|e| {
        format!(
            "Не удалось определить путь к скрипту {}: {e}",
            script_path.display()
        )
    })?;
    if !script_path.is_file() {
        return Err(format!("Скрипт не найден: {}", script_path.display()));
    }
    let script_dir = script_path
        .parent()
        .ok_or_else(|| "У скрипта нет родительской папки".to_string())?;
    let script_name = script_path
        .file_name()
        .ok_or_else(|| "У скрипта нет имени файла".to_string())?;
    let stem = script_path
        .file_stem()
        .ok_or_else(|| "У скрипта нет имени для выходного файла".to_string())?;

    if let Some(icon) = &icon_path {
        if !icon.is_file() {
            return Err(format!("Файл иконки не найден: {}", icon.display()));
        }
    }
    for data in &additional_data {
        if !data.exists() {
            return Err(format!(
                "Ресурс для --add-data не найден: {}",
                data.display()
            ));
        }
    }

    let mut seen = HashSet::new();
    let dependencies: Vec<String> = dependencies
        .into_iter()
        .map(|dep| dep.trim().to_string())
        .filter(|dep| !dep.is_empty() && seen.insert(dep.to_ascii_lowercase()))
        .collect();

    let python = find_python_executable()?;
    let uv = which("uv").ok();
    let temp_dir = tempfile::Builder::new()
        .prefix("halium_build_")
        .tempdir()
        .map_err(|e| format!("Ошибка создания временной папки: {e}"))?;
    let venv_dir = temp_dir.path().join("venv");
    #[cfg(windows)]
    let venv_python = venv_dir.join("Scripts").join("python.exe");
    #[cfg(not(windows))]
    let venv_python = venv_dir.join("bin").join("python");

    log_step(
        tx,
        BuildStep::CreatingVenv,
        format!("Создание чистого venv: {}", venv_dir.display()),
    );
    create_venv(&python, uv.as_deref(), &venv_dir, &venv_python, tx)?;

    log_step(
        tx,
        BuildStep::InstallingDependencies,
        "Установка PyInstaller и зависимостей в изолированное окружение...",
    );
    let mut install_cmd = if let Some(uv) = uv.as_deref() {
        let mut cmd = Command::new(uv);
        cmd.args(["pip", "install", "--python"]).arg(&venv_python);
        cmd
    } else {
        let mut cmd = Command::new(&venv_python);
        cmd.args(["-I", "-m", "pip", "install", "--disable-pip-version-check"]);
        cmd
    };
    install_cmd.arg("pyinstaller");
    for dep in &dependencies {
        install_cmd.arg(dep);
    }
    run_command_streaming(
        install_cmd,
        tx,
        "Не удалось установить PyInstaller и зависимости",
    )
    .map_err(|e| format!("{e}\nПроверьте имена пакетов и подключение к интернету."))?;

    log_step(tx, BuildStep::CompilingExe, "Запуск PyInstaller...");
    let dist_dir = temp_dir.path().join("dist");
    let work_dir = temp_dir.path().join("build");
    let spec_dir = temp_dir.path().join("spec");
    fs::create_dir_all(&spec_dir)
        .map_err(|e| format!("Не удалось создать каталог для .spec: {e}"))?;

    let mut py_cmd = Command::new(&venv_python);
    py_cmd
        .args([
            "-I",
            "-m",
            "PyInstaller",
            "--noconfirm",
            "--clean",
            "--onefile",
        ])
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg("--distpath")
        .arg(&dist_dir)
        .arg("--workpath")
        .arg(&work_dir)
        .arg("--specpath")
        .arg(&spec_dir);
    if is_gui {
        py_cmd.arg("--noconsole");
        log(tx, "Добавлен флаг: --noconsole (GUI приложение)");
    } else {
        py_cmd.arg("--console");
        log(tx, "Режим: --console (консольное приложение)");
    }
    if let Some(icon) = &icon_path {
        py_cmd.arg("--icon").arg(icon);
        log(tx, format!("Добавлена иконка: {}", icon.display()));
    }
    for data in &additional_data {
        let mut pair = OsString::new();
        pair.push(data.as_os_str());
        pair.push(if cfg!(windows) { ";." } else { ":." });
        py_cmd.arg("--add-data").arg(&pair);
        log(tx, format!("Добавлен ресурс: {}", data.display()));
    }
    for module in collect_all_modules(&dependencies) {
        py_cmd.arg("--collect-all").arg(module);
        log(
            tx,
            format!("Автоматически добавлен флаг --collect-all {module}"),
        );
    }
    for dep in &dependencies {
        if let Some(name) = metadata_name(dep) {
            py_cmd.arg("--copy-metadata").arg(name);
            log(
                tx,
                format!("Добавлен флаг сохранения метаданных: --copy-metadata {name}"),
            );
        }
    }
    py_cmd.arg(script_name).current_dir(script_dir);
    run_command_streaming(py_cmd, tx, "Ошибка выполнения PyInstaller")?;

    let mut exe_name = stem.to_os_string();
    if cfg!(windows) {
        exe_name.push(".exe");
    }
    let built_exe = dist_dir.join(&exe_name);
    let target_exe = script_dir.join(&exe_name);
    if !built_exe.is_file() {
        return Err(format!(
            "PyInstaller завершился, но собранный файл не найден: {}",
            built_exe.display()
        ));
    }

    log_step(
        tx,
        BuildStep::CleaningUp,
        "Копирование EXE и очистка временных файлов...",
    );
    fs::copy(&built_exe, &target_exe)
        .map_err(|e| format!("Не удалось скопировать EXE в {}: {e}", target_exe.display()))?;
    drop(temp_dir);
    Ok(target_exe)
}

/// Основной фоновый пайплайн сборки EXE. Временные файлы удаляются через RAII.
pub fn run_build_pipeline(options: BuildOptions, tx: Sender<LogMessage>) {
    match build_script(options, &tx) {
        Ok(exe_path) => log_step(
            &tx,
            BuildStep::Completed(exe_path.clone()),
            format!("Готово: {}", exe_path.display()),
        ),
        Err(error) => {
            let _ = tx.send(LogMessage {
                step: Some(BuildStep::Failed(error.clone())),
                text: format!("Ошибка сборки: {error}"),
                is_error: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_all_maps_distribution_back_to_import_name() {
        let deps = vec!["scikit-learn".to_string(), "Pillow".to_string()];
        assert_eq!(collect_all_modules(&deps), vec!["sklearn"]);
        let gui = vec!["customtkinter".to_string()];
        assert_eq!(collect_all_modules(&gui), vec!["customtkinter"]);
    }

    #[test]
    fn metadata_names_strip_versions_and_extras() {
        assert_eq!(metadata_name("requests>=2.0"), Some("requests"));
        assert_eq!(metadata_name("python-dotenv[cli]"), Some("python-dotenv"));
        assert_eq!(metadata_name("./local-package"), None);
        assert_eq!(metadata_name("https://example.invalid/pkg.whl"), None);
    }
}

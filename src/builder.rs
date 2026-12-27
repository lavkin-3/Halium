use std::collections::{HashSet, VecDeque};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use which::which;

use crate::package_map::{same_package, COLLECT_ALL_MODULES};
use crate::process::hide_console;

#[derive(Debug, Clone)]
pub enum BuildStep {
    Analyzing,
    CreatingVenv,
    InstallingDependencies,
    CompilingExe,
    CleaningUp,
    Completed(PathBuf),
    Cancelled,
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
    pub optional_dependencies: Vec<String>,
    pub is_gui: bool,
    pub icon_path: Option<PathBuf>,
    pub additional_data: Vec<PathBuf>,
    pub control: BuildControl,
}

pub const BUILD_CANCELLED: &str = "Сборка отменена пользователем";

#[derive(Debug, Clone, Default)]
pub struct BuildControl {
    cancel: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
}

impl BuildControl {
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(pid) = self.pid() {
            kill_process_tree(pid);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn pid(&self) -> Option<u32> {
        self.child_pid.lock().ok().and_then(|pid| *pid)
    }

    fn set_pid(&self, pid: Option<u32>) {
        if let Ok(mut slot) = self.child_pid.lock() {
            *slot = pid;
        }
    }
}

fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.arg("/PID").arg(pid.to_string()).arg("/T").arg("/F");
        hide_console(&mut cmd);
        let _ = cmd.output();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .output();
    }
}

fn check_cancel(control: &BuildControl) -> Result<(), String> {
    if control.is_cancelled() {
        Err(BUILD_CANCELLED.to_string())
    } else {
        Ok(())
    }
}

fn probe_python(exe: &Path, launcher: bool) -> Option<PathBuf> {
    const PROBE: &str = "import sys; print(sys.executable if sys.version_info >= (3, 10) else '')";
    let mut cmd = Command::new(exe);
    if launcher {
        cmd.arg("-3");
    }
    hide_console(&mut cmd);
    let output = cmd
        .args(["-X", "utf8", "-c", PROBE])
        .stdin(Stdio::null())
        .output()
        .ok()?;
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

fn read_stream<R: std::io::Read>(
    reader: R,
    tx: &Sender<LogMessage>,
    stream_name: &str,
) -> VecDeque<String> {
    let mut tail = VecDeque::new();
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                let _ = tx.send(LogMessage {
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
                let _ = tx.send(LogMessage {
                    step: None,
                    text: format!("Ошибка чтения {stream_name}: {e}"),
                    is_error: true,
                });
                break;
            }
        }
    }
    tail
}

/// Выполняет команду, транслирует stdout/stderr в UI и возвращает хвост stderr при ошибке.
fn run_command_streaming(
    mut cmd: Command,
    tx: &Sender<LogMessage>,
    error_prefix: &str,
    control: &BuildControl,
) -> Result<(), String> {
    check_cancel(control)?;
    hide_console(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{error_prefix}: {e}"))?;
    control.set_pid(Some(child.id()));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let tx_out = tx.clone();
    let out_thread = std::thread::spawn(move || {
        if let Some(out) = stdout {
            read_stream(out, &tx_out, "stdout");
        }
    });

    let tx_err = tx.clone();
    let err_thread = std::thread::spawn(move || {
        stderr
            .map(|err| read_stream(err, &tx_err, "stderr"))
            .unwrap_or_default()
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if control.is_cancelled() {
                    kill_process_tree(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                control.set_pid(None);
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err(format!(
                    "{error_prefix}: не удалось дождаться процесса: {e}"
                ));
            }
        }
    };
    control.set_pid(None);
    let _ = out_thread.join();
    let tail = err_thread.join().unwrap_or_default();
    if control.is_cancelled() {
        return Err(BUILD_CANCELLED.to_string());
    }
    let Some(status) = status else {
        return Err(BUILD_CANCELLED.to_string());
    };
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
    control: &BuildControl,
) -> Result<(), String> {
    check_cancel(control)?;
    if let Some(uv) = uv {
        log(tx, "Создание venv через uv...");
        let mut cmd = Command::new(uv);
        cmd.arg("venv").arg("--python").arg(python).arg(venv_dir);
        match run_command_streaming(cmd, tx, "Сбой создания venv через uv", control)
        {
            Ok(()) if venv_python.is_file() => return Ok(()),
            Ok(()) => log(
                tx,
                "uv не создал интерпретатор venv — пробуем python -m venv.",
            ),
            Err(e) if e == BUILD_CANCELLED => return Err(e),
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
    cmd.args(["-I", "-X", "utf8", "-m", "venv"]).arg(venv_dir);
    run_command_streaming(cmd, tx, "Сбой создания venv через python", control)?;
    if !venv_python.is_file() {
        return Err(format!(
            "Интерпретатор venv не найден: {}",
            venv_python.display()
        ));
    }
    Ok(())
}

fn install_packages(
    uv: Option<&Path>,
    venv_python: &Path,
    packages: &[String],
    tx: &Sender<LogMessage>,
    control: &BuildControl,
    error_prefix: &str,
) -> Result<(), String> {
    let mut cmd = if let Some(uv) = uv {
        let mut cmd = Command::new(uv);
        cmd.args(["pip", "install", "--python"]).arg(venv_python);
        cmd
    } else {
        let mut cmd = Command::new(venv_python);
        cmd.args([
            "-I",
            "-X",
            "utf8",
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
        ]);
        cmd
    };
    for package in packages {
        cmd.arg(package);
    }
    run_command_streaming(cmd, tx, error_prefix, control)
}

fn add_data_argument(source: &Path, destination: Option<&OsStr>) -> OsString {
    let destination = match destination {
        Some(destination) => destination,
        None if source.is_dir() => source.file_name().unwrap_or_else(|| OsStr::new(".")),
        None => OsStr::new("."),
    };
    let mut argument = OsString::new();
    argument.push(source.as_os_str());
    argument.push(if cfg!(windows) { ";" } else { ":" });
    argument.push(destination);
    argument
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

/// Делит зависимости на обязательные и опциональные, сравнивая имена по PEP 503.
pub fn split_dependencies(
    dependencies: &[String],
    optional_dependencies: &[String],
) -> (Vec<String>, Vec<String>) {
    let required = dependencies
        .iter()
        .filter(|dep| {
            !optional_dependencies
                .iter()
                .any(|opt| same_package(opt, dep))
        })
        .cloned()
        .collect();
    (required, optional_dependencies.to_vec())
}

fn available_output_path(dir: &Path, file_name: &OsStr) -> PathBuf {
    let target = dir.join(file_name);
    if !target.exists() {
        return target;
    }
    let file_name = Path::new(file_name);
    let stem = file_name.file_stem().unwrap_or_default();
    let extension = file_name.extension();
    for index in 1u64.. {
        let mut name = stem.to_os_string();
        name.push(format!(" ({index})"));
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("exhausted all output file suffixes")
}

pub fn build_script(options: BuildOptions, tx: &Sender<LogMessage>) -> Result<PathBuf, String> {
    let BuildOptions {
        script_path,
        dependencies,
        optional_dependencies,
        is_gui,
        icon_path,
        additional_data,
        control,
    } = options;

    check_cancel(&control)?;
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
    let mut seen_optional = HashSet::new();
    let optional_dependencies: Vec<String> = optional_dependencies
        .into_iter()
        .map(|dep| dep.trim().to_string())
        .filter(|dep| !dep.is_empty() && seen_optional.insert(dep.to_ascii_lowercase()))
        .filter(|dep| {
            !dependencies.iter().any(|required| {
                same_package(
                    metadata_name(required).unwrap_or(required.as_str()),
                    metadata_name(dep).unwrap_or(dep.as_str()),
                )
            })
        })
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
    create_venv(
        &python,
        uv.as_deref(),
        &venv_dir,
        &venv_python,
        tx,
        &control,
    )?;
    check_cancel(&control)?;

    log_step(
        tx,
        BuildStep::InstallingDependencies,
        "Установка PyInstaller и зависимостей в изолированное окружение...",
    );
    let mut required_packages = vec!["pyinstaller".to_string()];
    required_packages.extend(dependencies.iter().cloned());
    let mut packages = required_packages.clone();
    packages.extend(optional_dependencies.iter().cloned());
    log(tx, format!("Пакеты к установке: {}", packages.join(", ")));
    if let Err(error) = install_packages(
        uv.as_deref(),
        &venv_python,
        &required_packages,
        tx,
        &control,
        "Не удалось установить PyInstaller и зависимости",
    ) {
        if error == BUILD_CANCELLED {
            return Err(error);
        }
        return Err(format!(
            "{error}\nПроверьте имена пакетов и подключение к интернету."
        ));
    }
    check_cancel(&control)?;

    let mut failed_optional = HashSet::new();
    for dep in &optional_dependencies {
        check_cancel(&control)?;
        log(tx, format!("Установка опционального пакета: {dep}"));
        if let Err(error) = install_packages(
            uv.as_deref(),
            &venv_python,
            std::slice::from_ref(dep),
            tx,
            &control,
            &format!("Не удалось установить опциональный пакет {dep}"),
        ) {
            if error == BUILD_CANCELLED {
                return Err(error);
            }
            log(
                tx,
                format!(
                    "Предупреждение: опциональный пакет {dep} не установлен — сборка продолжится без него. {error}"
                ),
            );
            failed_optional.insert(dep.clone());
        }
    }
    check_cancel(&control)?;
    let mut active_dependencies = dependencies.clone();
    for dep in &optional_dependencies {
        if !failed_optional.contains(dep) {
            active_dependencies.push(dep.clone());
        }
    }

    check_cancel(&control)?;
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
            "-X",
            "utf8",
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
        let pair = add_data_argument(data, None);
        py_cmd.arg("--add-data").arg(&pair);
        log(tx, format!("Добавлен ресурс: {}", data.display()));
    }
    for module in collect_all_modules(&active_dependencies) {
        py_cmd.arg("--collect-all").arg(module);
        log(
            tx,
            format!("Автоматически добавлен флаг --collect-all {module}"),
        );
    }
    for dep in &active_dependencies {
        if let Some(name) = metadata_name(dep) {
            py_cmd.arg("--copy-metadata").arg(name);
            log(
                tx,
                format!("Добавлен флаг сохранения метаданных: --copy-metadata {name}"),
            );
        }
    }
    py_cmd.arg(script_name).current_dir(script_dir);
    run_command_streaming(py_cmd, tx, "Ошибка выполнения PyInstaller", &control)?;
    check_cancel(&control)?;

    let mut exe_name = stem.to_os_string();
    if cfg!(windows) {
        exe_name.push(".exe");
    }
    let built_exe = dist_dir.join(&exe_name);
    let existing_exe = script_dir.join(&exe_name);
    if !built_exe.is_file() {
        return Err(format!(
            "PyInstaller завершился, но собранный файл не найден: {}",
            built_exe.display()
        ));
    }

    check_cancel(&control)?;
    log_step(
        tx,
        BuildStep::CleaningUp,
        "Копирование EXE и очистка временных файлов...",
    );
    let target_exe = available_output_path(script_dir, &exe_name);
    if target_exe != existing_exe {
        log(
            tx,
            format!(
                "Файл {} уже существует — новая сборка сохранена как {}",
                existing_exe.display(),
                target_exe.display()
            ),
        );
    }
    check_cancel(&control)?;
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
        Err(error) if error == BUILD_CANCELLED => {
            let _ = tx.send(LogMessage {
                step: Some(BuildStep::Cancelled),
                text: error,
                is_error: false,
            });
        }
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

    #[test]
    fn same_package_follows_pep_503() {
        assert!(same_package("Pillow", "pillow"));
        assert!(same_package("scikit_learn", "scikit-learn"));
        assert!(same_package("Discord.Py", "discord.py"));
        assert!(same_package("discord.py", "discord-py"));
        assert!(same_package("discord.py", "discord_py"));
        assert!(same_package("Foo__Bar", "foo.-bar"));
        assert!(!same_package("requests", "requests-toolbelt"));
        assert!(!same_package("pillow", "pil"));
    }

    #[test]
    fn splits_optional_dependencies_from_the_full_list() {
        let all = vec![
            "requests".to_string(),
            "nonexistent_opt_pkg".to_string(),
            "discord-py".to_string(),
        ];
        let optional = vec!["nonexistent_opt_pkg".to_string(), "discord.py".to_string()];
        let (required, optional) = split_dependencies(&all, &optional);
        assert_eq!(required, vec!["requests".to_string()]);
        assert_eq!(
            optional,
            vec!["nonexistent_opt_pkg".to_string(), "discord.py".to_string()]
        );
    }

    #[test]
    fn existing_exe_gets_a_numbered_name() {
        let dir = tempfile::tempdir().unwrap();
        let name = OsStr::new("app.exe");
        assert_eq!(
            available_output_path(dir.path(), name),
            dir.path().join("app.exe")
        );
        fs::write(dir.path().join("app.exe"), b"old").unwrap();
        assert_eq!(
            available_output_path(dir.path(), name),
            dir.path().join("app (1).exe")
        );
        fs::write(dir.path().join("app (1).exe"), b"old").unwrap();
        let chosen = available_output_path(dir.path(), name);
        assert_eq!(chosen, dir.path().join("app (2).exe"));
        assert!(!chosen.exists());
    }

    #[test]
    fn streaming_decodes_non_utf8_and_utf8_lines() {
        let Ok(python) = find_python_executable() else {
            eprintln!("Python не найден — проверка потокового чтения пропущена");
            return;
        };
        let script = r#"import sys
sys.stdout.buffer.write(b'\xd0\x9f\xd1\x80\xd0\xb8\xd0\xb2\xd0\xb5\xd1\x82\n')
sys.stdout.buffer.write(b'\xcf\xf0\xe8\xe2\xe5\xf2\r\n')
sys.stderr.buffer.write(b'\xcf\xf0\xe8\xe2\xe5\xf2\n')"#;
        let mut cmd = Command::new(python);
        cmd.args(["-I", "-X", "utf8", "-c", script]);
        let (tx, rx) = std::sync::mpsc::channel();
        run_command_streaming(cmd, &tx, "проверка", &BuildControl::default()).unwrap();
        let messages: Vec<LogMessage> = rx.try_iter().collect();
        assert!(messages.iter().any(|message| message.text == "Привет"));
        let replacements = "\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}";
        assert_eq!(
            messages
                .iter()
                .filter(|message| message.text == replacements)
                .count(),
            2,
            "оба потока должны пережить невалидный UTF-8"
        );
        assert!(messages.iter().all(|message| !message.is_error));
    }

    #[test]
    fn add_data_argument_uses_type_based_destination() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data.txt");
        fs::write(&file, b"data").unwrap();
        let assets = dir.path().join("assets");
        fs::create_dir(&assets).unwrap();
        let separator = if cfg!(windows) { ";" } else { ":" };

        let mut expected_file = OsString::from(file.as_os_str());
        expected_file.push(separator);
        expected_file.push(".");
        assert_eq!(add_data_argument(&file, None), expected_file);

        let mut expected_assets = OsString::from(assets.as_os_str());
        expected_assets.push(separator);
        expected_assets.push("assets");
        assert_eq!(add_data_argument(&assets, None), expected_assets);

        let mut expected_explicit = OsString::from(assets.as_os_str());
        expected_explicit.push(separator);
        expected_explicit.push("custom/name");
        assert_eq!(
            add_data_argument(&assets, Some(OsStr::new("custom/name"))),
            expected_explicit
        );
    }

    #[test]
    fn cancel_stops_child_process_cleanly() {
        let Ok(python) = find_python_executable() else {
            eprintln!("Python не найден — проверка отмены пропущена");
            return;
        };
        let control = BuildControl::default();
        let mut cmd = Command::new(python);
        cmd.args(["-I", "-X", "utf8", "-c", "import time; time.sleep(15)"]);
        let (tx, _rx) = std::sync::mpsc::channel();
        let worker_control = control.clone();
        let handle = std::thread::spawn(move || {
            run_command_streaming(cmd, &tx, "тест отмены", &worker_control)
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut pid = None;
        while std::time::Instant::now() < deadline {
            if let Some(current) = control.pid() {
                pid = Some(current);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = pid.expect("дочерний процесс не запустился");
        control.request_cancel();
        let result = handle.join().expect("поток сборки упал");
        assert_eq!(result, Err(BUILD_CANCELLED.to_string()));
        assert!(control.is_cancelled());

        #[cfg(windows)]
        {
            let mut check = Command::new("tasklist");
            check.args(["/FI", &format!("PID eq {pid}"), "/NH"]);
            hide_console(&mut check);
            let output = check.output().expect("tasklist не запустился");
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(
                !text.contains(&pid.to_string()),
                "процесс {pid} всё ещё жив: {text}"
            );
        }
    }
}

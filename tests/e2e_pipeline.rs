use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::channel;

use halium::analyzer::analyze_python_script;
use halium::builder::{
    build_script, find_python_executable, split_dependencies, BuildOptions, LogMessage,
};

fn python() -> PathBuf {
    find_python_executable().expect("Python 3.10+ не найден")
}

#[test]
fn analysis_split_build_and_run_end_to_end() {
    let dir = tempfile::Builder::new()
        .prefix("halium_e2e_")
        .tempdir_in(std::env::temp_dir())
        .expect("не удалось создать временную папку");
    let script = dir.path().join("halium_e2e_app.py");
    fs::write(
        &script,
        r#"
try:
    import nonexistent_halium_opt_pkg_xyz
except ImportError:
    nonexistent_halium_opt_pkg_xyz = None

try:
    import packaging
except ImportError:
    packaging = None

import packaging

print("HALIUM_E2E_OK")
"#,
    )
    .unwrap();

    let analysis = analyze_python_script(&script, &python()).unwrap();
    let (dependencies, optional_dependencies) =
        split_dependencies(&analysis.external_packages, &analysis.optional_packages);

    assert!(
        optional_dependencies
            .iter()
            .any(|dep| dep == "nonexistent_halium_opt_pkg_xyz"),
        "опциональный пакет потерян: analysis={:?}, split={:?}",
        analysis.optional_packages,
        optional_dependencies
    );
    assert!(
        !dependencies
            .iter()
            .any(|dep| dep == "nonexistent_halium_opt_pkg_xyz"),
        "опциональный пакет не должен стать обязательным: {dependencies:?}"
    );
    assert!(
        dependencies.iter().any(|dep| dep == "packaging"),
        "обязательный пакет потерян: {dependencies:?}"
    );
    assert!(
        !optional_dependencies
            .iter()
            .any(|dep| dep == "packaging"),
        "пакет с обычным и опциональным импортом должен остаться обязательным: {optional_dependencies:?}"
    );

    let options = BuildOptions {
        script_path: script,
        dependencies,
        optional_dependencies,
        is_gui: false,
        icon_path: None,
        additional_data: Vec::new(),
    };
    let (tx, rx) = channel();
    let result = build_script(options, &tx);
    drop(tx);
    let messages: Vec<LogMessage> = rx.try_iter().collect();
    let logs: Vec<&str> = messages
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    let exe = result.unwrap_or_else(|error| {
        panic!("сборка не удалась: {error}\nЛог: {logs:#?}");
    });
    assert!(exe.is_file(), "собранный exe не найден: {}", exe.display());

    assert!(
        logs.iter()
            .any(|line| line.starts_with("Пакеты к установке:")
                && line.contains("packaging")
                && line.contains("nonexistent_halium_opt_pkg_xyz")),
        "в логе нет точного списка пакетов: {logs:#?}"
    );
    assert!(
        logs.iter().any(|line| line.contains(
            "Предупреждение: опциональный пакет nonexistent_halium_opt_pkg_xyz не установлен"
        )),
        "нет предупреждения об опциональном пакете: {logs:#?}"
    );
    for forbidden in [
        "--copy-metadata nonexistent_halium_opt_pkg_xyz",
        "--collect-all nonexistent_halium_opt_pkg_xyz",
    ] {
        assert!(
            !logs.iter().any(|line| line.contains(forbidden)),
            "неудачный опциональный пакет попал в {forbidden}: {logs:#?}"
        );
    }

    let mut run = Command::new(&exe);
    run.env("PATH", r"C:\Windows\System32")
        .env("PYTHONPATH", "")
        .env("PYTHONHOME", "")
        .current_dir(dir.path());
    #[cfg(windows)]
    halium::process::hide_console(&mut run);
    let output = run.output().expect("не удалось запустить собранный exe");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "exe завершился с ошибкой: stdout={stdout}, stderr={stderr}"
    );
    assert!(
        stdout.contains("HALIUM_E2E_OK"),
        "маркер не найден: stdout={stdout}, stderr={stderr}"
    );
}

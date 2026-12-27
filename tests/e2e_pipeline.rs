use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::channel;

use halium::analyzer::analyze_python_script;
use halium::builder::{
    build_script, find_python_executable, split_dependencies, BuildControl, BuildOptions,
    LogMessage,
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
import os
import sys

try:
    import nonexistent_halium_opt_pkg_xyz
except ImportError:
    nonexistent_halium_opt_pkg_xyz = None

try:
    import packaging
except ImportError:
    packaging = None

import packaging

with open(os.path.join(sys._MEIPASS, "assets", "data.txt"), encoding="utf-8") as handle:
    payload = handle.read().strip()

print("HALIUM_E2E_OK:" + payload)
"#,
    )
    .unwrap();
    let assets = dir.path().join("assets");
    fs::create_dir(&assets).unwrap();
    fs::write(assets.join("data.txt"), "payload").unwrap();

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
        additional_data: vec![assets],
        control: BuildControl::default(),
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
        stdout.contains("HALIUM_E2E_OK:payload"),
        "маркер или assets/data.txt не найдены: stdout={stdout}, stderr={stderr}"
    );
}

#[test]
fn analyzer_handles_local_directories_and_namespace_packages() {
    let dir = tempfile::Builder::new()
        .prefix("halium_analyzer_")
        .tempdir_in(std::env::temp_dir())
        .expect("не удалось создать временную папку");
    let script = dir.path().join("app.py");
    fs::write(
        &script,
        "import docx\nimport yaml\nimport PIL\nimport requests\nimport localpkg\nimport localns\n",
    )
    .unwrap();

    let docx = dir.path().join("docx");
    fs::create_dir(&docx).unwrap();
    fs::write(docx.join("README.txt"), "not python").unwrap();

    let yaml = dir.path().join("yaml");
    fs::create_dir(&yaml).unwrap();
    fs::write(yaml.join("readme.md"), "not python").unwrap();

    let pil = dir.path().join("PIL");
    fs::create_dir(&pil).unwrap();
    fs::write(pil.join("helper.py"), "VALUE = 1\n").unwrap();

    let requests = dir.path().join("requests");
    fs::create_dir(&requests).unwrap();
    fs::write(requests.join("helper.py"), "VALUE = 1\n").unwrap();

    let localpkg = dir.path().join("localpkg");
    fs::create_dir(&localpkg).unwrap();
    fs::write(localpkg.join("__init__.py"), "VALUE = 1\n").unwrap();

    let localns = dir.path().join("localns");
    fs::create_dir(&localns).unwrap();
    fs::write(localns.join("helper.py"), "VALUE = 1\n").unwrap();

    let result = analyze_python_script(&script, &python()).unwrap();
    let external: HashSet<&str> = result
        .external_packages
        .iter()
        .map(String::as_str)
        .collect();
    assert!(
        external.contains("python-docx"),
        "папка docx без .py не должна скрывать зависимость: {:?}",
        result.external_packages
    );
    assert!(
        external.contains("PyYAML"),
        "папка yaml без .py не должна скрывать зависимость: {:?}",
        result.external_packages
    );
    assert!(
        external.contains("Pillow"),
        "известный namespace PIL должен уступить PyPI: {:?}",
        result.external_packages
    );
    assert!(
        external.contains("requests"),
        "известный namespace requests должен уступить PyPI: {:?}",
        result.external_packages
    );
    assert!(
        !external.contains("localpkg"),
        "папка с __init__.py должна считаться локальным пакетом: {:?}",
        result.external_packages
    );
    assert!(
        !external.contains("localns"),
        "неизвестный namespace-пакет должен считаться локальным: {:?}",
        result.external_packages
    );
}

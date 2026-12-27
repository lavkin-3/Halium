use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::package_map::{pypi_package, GUI_MODULES, KNOWN_PACKAGES, PACKAGE_MAP};
use crate::process::hide_console;

#[derive(Debug, Clone)]
pub struct AnalysisResult {
    /// Сторонние дистрибутивы PyPI, необходимые скрипту.
    pub external_packages: Vec<String>,
    /// Дистрибутивы, которые импортируются только как опциональные.
    pub optional_packages: Vec<String>,
    /// Найден ли GUI-фреймворк (включая импорты из локальных модулей).
    pub is_gui: bool,
}

/// Разбирает исходники через AST Python: регулярные выражения ломались на комментариях,
/// многострочных конструкциях, относительных импортах и пакетах с `__init__.py`.
const ANALYZER_SCRIPT: &str = r#"
import ast
import sys
from pathlib import Path


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(1)


def main():
    if not hasattr(sys, "stdlib_module_names"):
        fail("Halium: требуется Python 3.10 или новее")

    entry = Path(sys.argv[1]).resolve()
    root = entry.parent
    pending = []
    visited = set()
    imports = set()
    optional_imports = set()
    known_packages = {
        name.strip().lower()
        for name in (sys.argv[2] if len(sys.argv) > 2 else "").split(",")
        if name.strip()
    }

    def add_file(path, module, is_package):
        key = path.resolve()
        if key in visited:
            return
        try:
            source = path.read_bytes()
        except OSError as exc:
            fail(f"Не удалось прочитать {path}: {exc}")
        visited.add(key)
        pending.append((path, module, is_package, source))

    def has_python_files(directory):
        try:
            return next(directory.rglob("*.py"), None) is not None
        except OSError:
            return False

    def enqueue_module(name):
        if not name:
            return False
        parts = name.split(".")
        if not all(part.isidentifier() for part in parts):
            return False
        local = False
        for i in range(1, len(parts) + 1):
            prefix = parts[:i]
            dir_path = root.joinpath(*prefix)
            init_path = dir_path / "__init__.py"
            if i < len(parts):
                if not dir_path.is_dir():
                    return local
                if init_path.is_file():
                    add_file(init_path, ".".join(prefix), True)
                    local = True
                elif has_python_files(dir_path):
                    if prefix[0].lower() in known_packages and not local:
                        return False
                    local = True
                else:
                    return local
            else:
                py_path = root.joinpath(*prefix[:-1], prefix[-1] + ".py")
                if py_path.is_file():
                    add_file(py_path, name, False)
                    local = True
                elif init_path.is_file():
                    add_file(init_path, name, True)
                    local = True
                elif dir_path.is_dir() and has_python_files(dir_path):
                    if prefix[0].lower() in known_packages and not local:
                        return False
                    local = True
        return local

    def add_import(name, optional=False):
        top = name.split(".")[0]
        if top.isidentifier():
            (optional_imports if optional else imports).add(top)

    def resolve_relative(level, module, package, path):
        parts = package.split(".") if package else []
        if level > len(parts):
            fail(f"Относительный импорт вне пакета: {path}")
        base = parts[: len(parts) - level + 1]
        if module:
            base.extend(module.split("."))
        return ".".join(base)

    def const_str(node):
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            return node.value
        return None

    class ImportVisitor(ast.NodeVisitor):
        def __init__(self, path, module, is_package):
            self.path = path
            self.package = module if is_package else module.rpartition(".")[0]
            self.type_checking_names = {"TYPE_CHECKING"}
            self.typing_module_names = {"typing"}
            self.import_module_names = set()
            self.importlib_module_names = {"importlib"}
            self.optional_depth = 0

        def add_import(self, name):
            add_import(name, self.optional_depth > 0)

        def visit_Import(self, node):
            for alias in node.names:
                top = alias.name.split(".")[0]
                bound = alias.asname or top
                if top == "typing":
                    self.typing_module_names.add(bound)
                if top == "importlib":
                    self.importlib_module_names.add(bound)
                if not enqueue_module(alias.name):
                    self.add_import(alias.name)

        def visit_ImportFrom(self, node):
            module = node.module or ""
            if node.level:
                target = resolve_relative(node.level, module, self.package, self.path)
            else:
                target = module

            if not node.level and target.split(".")[0] == "typing":
                for alias in node.names:
                    if alias.name == "TYPE_CHECKING":
                        self.type_checking_names.add(alias.asname or alias.name)
            if not node.level and target == "importlib":
                for alias in node.names:
                    if alias.name == "import_module":
                        self.import_module_names.add(alias.asname or alias.name)

            base_local = enqueue_module(target) if target else True
            if not base_local and not node.level:
                self.add_import(target)

            for alias in node.names:
                if alias.name != "*":
                    candidate = f"{target}.{alias.name}" if target else alias.name
                    enqueue_module(candidate)

        def visit_If(self, node):
            if self.is_type_checking(node.test):
                for child in node.orelse:
                    self.visit(child)
            else:
                self.generic_visit(node)

        def catches_import_error(self, handler):
            if handler.type is None:
                return False

            def matches(exc):
                if isinstance(exc, ast.Name):
                    return exc.id in {"ImportError", "ModuleNotFoundError"}
                return isinstance(exc, ast.Attribute) and exc.attr in {
                    "ImportError",
                    "ModuleNotFoundError",
                }

            if isinstance(handler.type, ast.Tuple):
                return any(matches(exc) for exc in handler.type.elts)
            return matches(handler.type)

        def visit_Try(self, node):
            optional = any(self.catches_import_error(handler) for handler in node.handlers)
            self.optional_depth += optional
            for child in node.body:
                self.visit(child)
            self.optional_depth -= optional
            for handler in node.handlers:
                self.visit(handler)
            for child in node.orelse:
                self.visit(child)
            for child in node.finalbody:
                self.visit(child)

        def is_type_checking(self, node):
            if isinstance(node, ast.Name):
                return node.id in self.type_checking_names
            return (
                isinstance(node, ast.Attribute)
                and node.attr == "TYPE_CHECKING"
                and isinstance(node.value, ast.Name)
                and node.value.id in self.typing_module_names
            )

        def visit_Call(self, node):
            func = node.func
            dynamic = False
            if isinstance(func, ast.Name) and (
                func.id in self.import_module_names or func.id == "__import__"
            ):
                dynamic = True
            elif (
                isinstance(func, ast.Attribute)
                and func.attr == "import_module"
                and isinstance(func.value, ast.Name)
                and func.value.id in self.importlib_module_names
            ):
                dynamic = True

            if dynamic and node.args:
                name = const_str(node.args[0])
                if name is not None:
                    if name.startswith("."):
                        package_expr = node.args[1] if len(node.args) > 1 else None
                        if isinstance(package_expr, ast.Name) and package_expr.id == "__package__":
                            package = self.package
                        else:
                            package = const_str(package_expr) if package_expr is not None else self.package
                        if package is not None:
                            level = len(name) - len(name.lstrip("."))
                            target = resolve_relative(level, name[level:], package, self.path)
                            if not enqueue_module(target):
                                self.add_import(target)
                    elif not enqueue_module(name):
                        self.add_import(name)
            self.generic_visit(node)

    add_file(entry, "__main__", False)
    while pending:
        path, module, is_package, source = pending.pop()
        try:
            tree = ast.parse(source, filename=str(path))
        except (SyntaxError, ValueError) as exc:
            fail(f"Не удалось разобрать {path}: {exc}")
        ImportVisitor(path, module, is_package).visit(tree)

    for name in sorted(sys.stdlib_module_names):
        print(f"STDLIB {name}")
    for name in sorted(imports):
        print(f"IMPORT {name}")
    for name in sorted(optional_imports - imports):
        print(f"OPTIONAL {name}")


if __name__ == "__main__":
    main()
"#;

/// Запускает AST-анализатор и сопоставляет найденные импорты с пакетами PyPI.
pub fn analyze_python_script(
    script_path: &Path,
    python_path: &Path,
) -> Result<AnalysisResult, String> {
    let script_path = std::path::absolute(script_path).map_err(|e| {
        format!(
            "Не удалось определить путь к скрипту {}: {e}",
            script_path.display()
        )
    })?;
    if !script_path.is_file() {
        return Err(format!("Скрипт не найден: {}", script_path.display()));
    }

    let known_packages = PACKAGE_MAP
        .iter()
        .map(|(module, _)| module.to_ascii_lowercase())
        .chain(
            KNOWN_PACKAGES
                .iter()
                .map(|package| package.to_ascii_lowercase()),
        )
        .collect::<Vec<_>>()
        .join(",");
    let mut cmd = Command::new(python_path);
    hide_console(&mut cmd);
    cmd.args(["-I", "-X", "utf8", "-c", ANALYZER_SCRIPT])
        .arg(&script_path)
        .arg(known_packages)
        .stdin(Stdio::null());
    let output = cmd.output().map_err(|e| {
        format!(
            "Не удалось запустить Python ({}): {e}",
            python_path.display()
        )
    })?;

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "Анализатор Python завершился с кодом {:?}",
                output.status.code()
            )
        } else {
            detail
        });
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("Некорректный UTF-8 в выводе анализатора: {e}"))?;
    let mut stdlib = HashSet::new();
    let mut imported = HashSet::new();
    let mut optional_imported = HashSet::new();
    for line in stdout.lines() {
        if let Some(name) = line.strip_prefix("STDLIB ") {
            if !name.is_empty() {
                stdlib.insert(name.to_string());
            }
        } else if let Some(name) = line.strip_prefix("IMPORT ") {
            if !name.is_empty() {
                imported.insert(name.to_string());
            }
        } else if let Some(name) = line.strip_prefix("OPTIONAL ") {
            if !name.is_empty() {
                optional_imported.insert(name.to_string());
            }
        }
    }
    if stdlib.is_empty() {
        return Err("Анализатор Python не вернул список стандартной библиотеки".to_string());
    }

    let mut required_packages = HashSet::new();
    let mut optional_external = HashSet::new();
    let mut is_gui = false;
    for module in imported.iter().chain(optional_imported.iter()) {
        if GUI_MODULES.contains(&module.as_str()) {
            is_gui = true;
        }
    }
    for module in &imported {
        if stdlib.contains(module) {
            continue;
        }
        let package = pypi_package(module).unwrap_or(module.as_str());
        if !package.is_empty() {
            required_packages.insert(package.to_string());
        }
    }
    for module in &optional_imported {
        if imported.contains(module) || stdlib.contains(module) {
            continue;
        }
        let package = pypi_package(module).unwrap_or(module.as_str());
        if !package.is_empty() && !required_packages.contains(package) {
            optional_external.insert(package.to_string());
        }
    }
    let mut external = required_packages;
    external.extend(optional_external.iter().cloned());
    let mut external_packages: Vec<String> = external.into_iter().collect();
    external_packages.sort();
    let mut optional_packages: Vec<String> = optional_external.into_iter().collect();
    optional_packages.sort();

    Ok(AnalysisResult {
        external_packages,
        optional_packages,
        is_gui,
    })
}

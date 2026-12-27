/// Соответствие имени импорта имени дистрибутива на PyPI.
/// Пакеты с совпадающими именами сюда не входят: для них используется имя импорта.
pub const PACKAGE_MAP: &[(&str, &str)] = &[
    ("cv2", "opencv-python"),
    ("PIL", "Pillow"),
    ("skimage", "scikit-image"),
    ("fitz", "PyMuPDF"),
    ("bs4", "beautifulsoup4"),
    ("dotenv", "python-dotenv"),
    ("telebot", "pyTelegramBotAPI"),
    ("telegram", "python-telegram-bot"),
    ("discord", "discord.py"),
    ("jwt", "PyJWT"),
    ("websocket", "websocket-client"),
    ("googleapiclient", "google-api-python-client"),
    ("dns", "dnspython"),
    ("yaml", "PyYAML"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("dateutil", "python-dateutil"),
    ("serial", "pyserial"),
    ("Crypto", "pycryptodome"),
    ("nacl", "PyNaCl"),
    ("OpenSSL", "pyOpenSSL"),
    ("jose", "python-jose"),
    ("sklearn", "scikit-learn"),
    ("win32api", "pywin32"),
    ("win32con", "pywin32"),
    ("win32gui", "pywin32"),
    ("win32process", "pywin32"),
    ("win32com", "pywin32"),
    ("pythoncom", "pywin32"),
    ("win32file", "pywin32"),
    ("win32event", "pywin32"),
    ("win32clipboard", "pywin32"),
    ("win32security", "pywin32"),
    ("win32service", "pywin32"),
    ("win32serviceutil", "pywin32"),
    ("win32net", "pywin32"),
    ("win32netcon", "pywin32"),
    ("win32pipe", "pywin32"),
    ("win32print", "pywin32"),
    ("win32timezone", "pywin32"),
    ("win32evtlog", "pywin32"),
    ("win32evtlogutil", "pywin32"),
    ("win32pdh", "pywin32"),
    ("win32profile", "pywin32"),
    ("win32trace", "pywin32"),
    ("win32ui", "pywin32"),
    ("win32uiole", "pywin32"),
    ("win32verstamp", "pywin32"),
    ("winerror", "pywin32"),
    ("pywintypes", "pywin32"),
    ("commctrl", "pywin32"),
    ("mmapfile", "pywin32"),
    ("odbc", "pywin32"),
    ("perfmon", "pywin32"),
    ("servicemanager", "pywin32"),
    ("sspi", "pywin32"),
    ("sspicon", "pywin32"),
    ("timer", "pywin32"),
    ("winxpgui", "pywin32"),
    ("winxptheme", "pywin32"),
    ("isapi", "pywin32"),
    ("adodbapi", "pywin32"),
    ("psycopg2", "psycopg2-binary"),
    ("sqlalchemy", "SQLAlchemy"),
    ("tortoise", "tortoise-orm"),
    ("wx", "wxPython"),
];

pub fn pypi_package(import_name: &str) -> Option<&'static str> {
    PACKAGE_MAP
        .iter()
        .find(|(module, _)| *module == import_name)
        .map(|(_, package)| *package)
}

/// Популярные пакеты, у которых имя импорта совпадает с именем на PyPI.
pub const KNOWN_PACKAGES: &[&str] = &[
    "requests",
    "numpy",
    "pandas",
    "scipy",
    "matplotlib",
    "flask",
    "fastapi",
    "uvicorn",
    "django",
    "pydantic",
    "sqlalchemy",
    "httpx",
    "aiohttp",
    "click",
    "typer",
    "rich",
    "tqdm",
    "colorama",
    "pytest",
    "openpyxl",
    "psutil",
    "pyinstaller",
    "pygments",
    "jinja2",
    "cryptography",
    "paramiko",
    "selenium",
    "playwright",
    "sympy",
    "networkx",
    "lxml",
    "toml",
    "tomli",
    "attrs",
    "packaging",
    "urllib3",
    "certifi",
    "chardet",
    "idna",
    "customtkinter",
    "pygame",
    "pyqt5",
    "pyqt6",
    "pyside6",
    "kivy",
    "boto3",
    "loguru",
    "watchdog",
    "tabulate",
    "torch",
    "transformers",
    "gradio",
    "streamlit",
];

fn normalize_package_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut separator = false;
    for ch in name.chars() {
        if matches!(ch, '-' | '_' | '.') {
            if !separator {
                normalized.push('-');
                separator = true;
            }
        } else {
            normalized.push(ch.to_ascii_lowercase());
            separator = false;
        }
    }
    normalized
}

/// Сравнивает имена пакетов по правилам PyPI (PEP 503).
pub fn same_package(left: &str, right: &str) -> bool {
    normalize_package_name(left) == normalize_package_name(right)
}

fn dependency_base_name(dependency: &str) -> Option<&str> {
    dependency
        .trim()
        .split(|c: char| c.is_whitespace() || "<>=!~[;@".contains(c))
        .next()
        .filter(|name| !name.is_empty())
}

/// Проверяет имя дистрибутива PyPI по значениям `PACKAGE_MAP` и `KNOWN_PACKAGES`.
pub fn is_known_package(dependency: &str) -> bool {
    let Some(name) = dependency_base_name(dependency) else {
        return false;
    };
    PACKAGE_MAP
        .iter()
        .any(|(_, package)| same_package(package, name))
        || KNOWN_PACKAGES
            .iter()
            .any(|package| same_package(package, name))
}

/// Если введено имя импорта из `PACKAGE_MAP`, возвращает пару (импорт, дистрибутив).
pub fn package_hint(dependency: &str) -> Option<(&'static str, &'static str)> {
    let name = dependency_base_name(dependency)?;
    PACKAGE_MAP
        .iter()
        .find(|(module, _)| same_package(module, name))
        .copied()
}

pub const GUI_MODULES: &[&str] = &[
    "tkinter",
    "customtkinter",
    "PyQt5",
    "PyQt6",
    "PySide2",
    "PySide6",
    "pygame",
    "kivy",
    "wx",
    "flet",
];

/// Пары «имя модуля для PyInstaller» — «имя дистрибутива для pip».
pub const COLLECT_ALL_MODULES: &[(&str, &str)] = &[
    ("customtkinter", "customtkinter"),
    ("certifi", "certifi"),
    ("imageio", "imageio"),
    ("scipy", "scipy"),
    ("sklearn", "scikit-learn"),
    ("matplotlib", "matplotlib"),
    ("torch", "torch"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_only_real_pypi_renames() {
        assert_eq!(pypi_package("bs4"), Some("beautifulsoup4"));
        assert_eq!(pypi_package("yaml"), Some("PyYAML"));
        assert_eq!(pypi_package("PIL"), Some("Pillow"));
        assert_eq!(pypi_package("Crypto"), Some("pycryptodome"));
        assert_eq!(pypi_package("requests"), None);
    }

    #[test]
    fn marks_packages_outside_known_lists_as_unknown() {
        assert!(is_known_package("Pillow"));
        assert!(is_known_package("pillow>=10"));
        assert!(is_known_package("scikit_learn"));
        assert!(is_known_package("discord.py"));
        assert!(is_known_package("requests"));
        assert!(is_known_package("numpy"));
        assert!(is_known_package("python-telegram-bot"));
        assert!(is_known_package("PyJWT"));
        assert!(!is_known_package("telegram"));
        assert!(!is_known_package("jwt"));
        assert!(!is_known_package("PIL"));
        assert!(!is_known_package("halium_unknown_package"));
        assert!(!is_known_package(""));
    }

    #[test]
    fn all_package_map_distributions_are_known() {
        for (module, package) in PACKAGE_MAP {
            assert!(
                is_known_package(package),
                "дистрибутив {package} из маппинга {module} должен быть известен"
            );
        }
    }

    #[test]
    fn maps_pywin32_modules_to_distribution() {
        for module in [
            "win32file",
            "win32event",
            "win32clipboard",
            "winerror",
            "pywintypes",
        ] {
            assert_eq!(pypi_package(module), Some("pywin32"), "{module}");
        }
    }

    #[test]
    fn suggests_distribution_for_import_names() {
        assert_eq!(
            package_hint("telegram"),
            Some(("telegram", "python-telegram-bot"))
        );
        assert_eq!(package_hint("jwt"), Some(("jwt", "PyJWT")));
        assert_eq!(package_hint("PIL"), Some(("PIL", "Pillow")));
        assert_eq!(package_hint("requests"), None);
    }
}

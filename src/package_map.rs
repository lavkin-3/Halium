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

/// Проверяет, есть ли зависимость (по имени импорта или дистрибутива) в `PACKAGE_MAP`
/// или в списке популярных пакетов `KNOWN_PACKAGES`.
pub fn is_known_package(dependency: &str) -> bool {
    let name = dependency
        .trim()
        .split(|c: char| c.is_whitespace() || "<>=!~[;@".contains(c))
        .next()
        .unwrap_or("");
    if name.is_empty() {
        return false;
    }
    PACKAGE_MAP
        .iter()
        .any(|(module, package)| same_package(module, name) || same_package(package, name))
        || KNOWN_PACKAGES
            .iter()
            .any(|package| same_package(package, name))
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
        assert!(!is_known_package("halium_unknown_package"));
        assert!(!is_known_package(""));
    }
}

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
}

# Віджет Тривога

Нативний віджет карти повітряних тривог України для панелі завдань Windows 11.  
Реалізовано у двох незалежних варіантах, розкладених по папках за мовою програмування:

## Структура

### [`rust/`](rust/) — основний (рекомендований)
- **Стек:** Rust + Win32 API + Direct2D + DirectWrite + WinHTTP (`windows 0.58`).
- **Переваги:** один автономний `.exe` (~0.9 МБ), **~16–18 МБ RAM**, **~0.07% CPU** у пасивному режимі, вшиті метадані PE (`Видавець: Kawoman`, `Віджет Тривога`) та іконка `assets/tryvoga.ico`.
- **Запуск:** `rust\start_widget.bat`, `rust\run_widget.vbs` або `rust\target\release\tryvoga_widget.exe`.
- **Збірка та тести:**
  ```powershell
  cd rust
  cargo test
  cargo build --release
  ```

### [`python/`](python/) — прототип / альтернатива
- **Стек:** Python 3.12 + PyQt6 + requests.
- **Особливості:** ~48 МБ RAM у пасивному режимі; містить 15 unit/offscreen-тестів у `python\tests\test_tryvoga.py`.
- **Запуск:** `python\start_widget.bat`, `python\run_widget.vbs` або `pythonw.exe python\app.py`.
- **Тести:**
  ```powershell
  $env:PYTHONDONTWRITEBYTECODE = '1'
  pytest -p no:cacheprovider python\tests\test_tryvoga.py -v
  ```

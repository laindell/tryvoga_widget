@echo off
if exist "%~dp0target\release\tryvoga_widget.exe" (
    start "" "%~dp0target\release\tryvoga_widget.exe" %*
) else (
    start "" pythonw.exe "%~dp0app.py" %*
)

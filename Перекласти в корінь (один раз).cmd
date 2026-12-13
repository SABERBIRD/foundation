@echo off
chcp 65001 >nul
title Скриня: перекласти все в корінь
cd /d "%~dp0"
rem One time only: files from the old year/month folders go to the archive's top under their own names.
rem First a preview; nothing moves until you type "так". If anything fails, every file goes back.

echo Закрий вікно Скрині, поки працює цей крок.
echo.
set /p DATA="Папка архіву (де лежить skrynia.sqlite), наприклад W:\Скриня: "
if "%DATA%"=="" exit /b 1

echo.
echo Збираю інструмент. Перший раз це довго...
pushd rust
cargo build --release -q -p skrynia-cli
if errorlevel 1 (
  popd
  echo Збірка не вдалася. Сфотографуй або скопіюй текст вище й надішли мені.
  pause
  exit /b 1
)
popd

echo.
"%~dp0rust\target\release\skrynia-rs.exe" --data "%DATA%" to-root
if errorlevel 1 (
  pause
  exit /b 1
)
echo.
set /p OK="Перекласти? Напиши так і натисни Enter (будь-що інше — нічого не робити): "
if /i not "%OK%"=="так" (
  echo Нічого не змінено.
  pause
  exit /b 0
)
"%~dp0rust\target\release\skrynia-rs.exe" --data "%DATA%" to-root --apply
pause
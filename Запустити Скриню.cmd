@echo off
chcp 65001 >nul
title Скриня
cd /d "%~dp0"

echo [1/3] Оновлюю код з GitHub...
git pull --ff-only
if errorlevel 1 (
  echo.
  echo Оновити не вийшло ^(мабуть, є локальні зміни або немає мережі^).
  echo Запускаю ту версію, що вже є.
)

echo.
tasklist /FI "IMAGENAME eq skrynia.exe" 2>nul | find /I "skrynia.exe" >nul
if not errorlevel 1 (
  echo Скриня ще відкрита. Закриваю її, щоб поставити нову версію...
  taskkill /IM skrynia.exe >nul 2>&1
  for /L %%i in (1,1,10) do (
    tasklist /FI "IMAGENAME eq skrynia.exe" 2>nul | find /I "skrynia.exe" >nul || goto :closed
    timeout /t 1 /nobreak >nul
  )
  taskkill /IM skrynia.exe /F >nul 2>&1
  timeout /t 1 /nobreak >nul
)
:closed

echo.
echo [2/3] Збираю програму. Перший раз це довго, далі лише хвилину чи менше...
pushd rust
cargo build --release -p skrynia-app
if errorlevel 1 (
  popd
  echo.
  echo Збірка не вдалася. Сфотографуй або скопіюй текст вище й надішли мені.
  pause
  exit /b 1
)
popd

echo.
echo [3/3] Відкриваю Скриню...
start "" "%~dp0rust\target\release\skrynia.exe"

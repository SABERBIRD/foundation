@echo off
chcp 65001 >nul
title Скриня
cd /d "%~dp0"
rem Moving the old year/month folders now lives in the Скриня window: a bar at the top with one button.
rem This file only opens Скриня, the same way as «Запустити Скриню.cmd».
echo Перекладати тепер можна прямо в Скрині: угорі вікна буде рядок із кнопкою «Перекласти».
echo Відкриваю Скриню...
call "%~dp0Запустити Скриню.cmd"

@echo off
setlocal EnableExtensions DisableDelayedExpansion
if "%~1"=="" goto aide
if not "%~2"=="" goto aide
if not exist "%~f1\." goto aide
if not exist "%~dp0fnv_rengine.exe" goto absent
set "rapport=%~dp0plugins-%RANDOM%-%RANDOM%.html"
echo Lecture des en-tetes ESM et ESP. Gardez le dossier inchange.
"%~dp0fnv_rengine.exe" --data "%~f1" plugins "%rapport%"
if errorlevel 1 goto erreur
echo.
echo Rapport enregistre dans "%rapport%"
echo Ouvrez le rapport pour simuler un ordre ou verifier une sauvegarde.
pause
exit /b 0
:aide
echo Glissez un seul dossier Data sur Plugins.cmd.
goto fin
:absent
echo Placez Plugins.cmd a cote de fnv_rengine.exe.
goto fin
:erreur
echo Aucun rapport complet. Consultez les erreurs ci-dessus.
:fin
pause
exit /b 1

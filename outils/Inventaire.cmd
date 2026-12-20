@echo off
setlocal EnableExtensions DisableDelayedExpansion
if "%~1"=="" goto aide
if not "%~2"=="" goto aide
if not exist "%~f1\." goto aide
if not exist "%~dp0fnv_rengine.exe" goto absent
set "numero=0"
:prochain
set /a "numero+=1" >nul
set "rapport=%~dp0ressources-%numero%.html"
if exist "%rapport%" goto prochain
echo Examinez les contenus de toutes les versions, y compris les fichiers masques.
echo Conservez le dossier inchange jusqu'a la fin de la lecture.
"%~dp0fnv_rengine.exe" --data "%~f1" audit "%rapport%" --contenu
if errorlevel 1 goto erreur
echo.
echo Rapport enregistre dans "%rapport%"
echo Ouvrez comparer.html pour le comparer avec un second rapport.
pause
exit /b 0
:aide
echo Glissez un seul dossier Data sur Inventaire.cmd.
goto fin
:absent
echo Placez Inventaire.cmd a cote de fnv_rengine.exe.
goto fin
:erreur
echo Aucun rapport complet. Consultez les erreurs ci-dessus.
:fin
pause
exit /b 1

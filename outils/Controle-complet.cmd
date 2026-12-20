@echo off
setlocal EnableExtensions DisableDelayedExpansion
if "%~1"=="" goto aide
if not "%~2"=="" goto aide
if not exist "%~f1\." goto aide
if not exist "%~dp0fnv_rengine.exe" goto absent
set "rapport=%~dp0dossier-%RANDOM%-%RANDOM%.json"
echo Tous les fichiers ordinaires de Data et ses sous-dossiers seront lus.
echo Le JSON contient leurs chemins relatifs, tailles et empreintes.
echo Conservez le dossier inchange jusqu'a la fin de la lecture.
"%~dp0fnv_rengine.exe" --data "%~f1" empreintes "%rapport%" --complet
if errorlevel 1 goto erreur
echo.
echo Rapport enregistre dans "%rapport%"
echo Ouvrez comparer.html pour le comparer avec un second rapport complet.
pause
exit /b 0
:aide
echo Glissez un seul dossier Data sur Controle-complet.cmd.
goto fin
:absent
echo Placez Controle-complet.cmd a cote de fnv_rengine.exe.
goto fin
:erreur
echo Aucun rapport complet. Consultez les erreurs ci-dessus.
:fin
pause
exit /b 1

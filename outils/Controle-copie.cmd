@echo off
setlocal EnableExtensions DisableDelayedExpansion
if "%~1"=="" goto aide
if not "%~2"=="" goto aide
if not exist "%~f1\." goto aide
if not exist "%~dp0fnv_rengine.exe" goto absent
set "numero=0"
:prochain
set /a "numero+=1" >nul
set "rapport=%~dp0copie-%numero%.json"
if exist "%rapport%" goto prochain
echo Comparez deux listes de fichiers BSA, ESM, ESP et NAM apres le transfert.
echo Conservez le dossier inchange jusqu'a la fin de la lecture.
"%~dp0fnv_rengine.exe" --data "%~f1" empreintes "%rapport%"
if errorlevel 1 goto erreur
echo.
echo Rapport enregistre dans "%rapport%"
echo Ouvrez comparer.html pour le comparer avec un second rapport.
pause
exit /b 0
:aide
echo Glissez un seul dossier Data sur Controle-copie.cmd.
goto fin
:absent
echo Placez Controle-copie.cmd a cote de fnv_rengine.exe.
goto fin
:erreur
echo Aucun rapport complet. Consultez les erreurs ci-dessus.
:fin
pause
exit /b 1

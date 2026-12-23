#requires -Version 5.1
# Windows PowerShell, sans élévation. Voir GUIDE.md avant de lancer les deux exécutables.
[CmdletBinding(DefaultParameterSetName='Mesure')]
param(
    [Parameter(ParameterSetName='Mesure')][string]$Data,
    [Parameter(ParameterSetName='Mesure')][ValidateRange(30,1800)][int]$Delai = 300,
    [Parameter(Mandatory,ParameterSetName='Verification')][switch]$Verifier,
    [Parameter(Mandatory,ParameterSetName='Test')][switch]$AutoTest
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$angles = @('17 -6','77 -12','-43 -28')
$ordre = @('A1','B1','A2','B2')
$raison = 'Erreur locale'
$rapport = $null
$etape = 'Initialisation'

function Exiger([bool]$Condition, [string]$Message) {
    if (!$Condition) { $script:raison = $Message; throw $Message }
}

function Dossier-Local([string]$Chemin) {
    Exiger ($Chemin -match '^[a-z]:[\\/][^:?"\r\n]*$') 'Chemin local absolu attendu'
    $d = [IO.DirectoryInfo]::new($Chemin)
    $drive = [IO.DriveInfo]::new($d.Root.FullName)
    Exiger ($drive.DriveType -in @('Fixed','Removable')) 'Disque local attendu'
    Exiger ($d.Exists -and $null -ne $d.Parent) 'Dossier local introuvable ou racine du disque'
    for ($p = $d; $null -ne $p; $p = $p.Parent) {
        Exiger (!(($p.Attributes) -band [IO.FileAttributes]::ReparsePoint)) 'Lien ou jonction à éviter'
    }
    return $d.FullName.TrimEnd('\')
}

function Fichier-Local([string]$Nom) {
    $f = [IO.FileInfo]::new($Nom)
    Exiger ($f.Exists -and !($f.Attributes -band [IO.FileAttributes]::ReparsePoint)) 'Fichier local attendu, sans lien'
    return $f
}

function Verifier-PE([string]$Nom) {
    $r = [IO.BinaryReader]::new([IO.File]::OpenRead($Nom))
    try {
        Exiger ($r.ReadUInt16() -eq 0x5a4d) 'Executable absent ou invalide'
        $r.BaseStream.Position = 60
        $offset = $r.ReadInt32()
        Exiger ($offset -ge 64 -and $offset -le ($r.BaseStream.Length-26)) 'En-tête PE invalide'
        $r.BaseStream.Position = $offset
        Exiger ($r.ReadUInt32() -eq 0x4550 -and $r.ReadUInt16() -eq 0x8664) 'Windows AMD64 requis'
        $r.BaseStream.Position = $offset + 24
        Exiger ($r.ReadUInt16() -eq 0x20b) 'PE32+ requis'
    } finally { $r.Dispose() }
}

function Verifier-Kit([string]$Dossier) {
    $liste = Fichier-Local ([IO.Path]::Combine($Dossier, 'SHA256SUMS.txt'))
    $hashes = @{}
    foreach ($ligne in [IO.File]::ReadAllLines($liste.FullName, $utf8)) {
        if (!$ligne.Trim()) { continue }
        Exiger ($ligne -match '^([0-9a-f]{64}) [ *]([a-z0-9_][a-z0-9_ .-]*[a-z0-9])$') 'Format SHA256SUMS.txt invalide'
        $hash = $Matches[1]
        $nom = $Matches[2]
        Exiger (!$hashes.ContainsKey($nom) -and $nom -ne 'SHA256SUMS.txt') 'Entrée de manifeste en double ou circulaire'
        $f = Fichier-Local ([IO.Path]::Combine($Dossier, $nom))
        Exiger ((Get-FileHash -Algorithm SHA256 -LiteralPath $f.FullName).Hash -eq $hash) 'SHA-256 incompatible'
        $hashes[$nom] = $hash.ToLowerInvariant()
    }
    foreach ($nom in @('Controle-5070.ps1','GUIDE.md','Reference.exe','Candidat.exe')) {
        Exiger ($hashes.ContainsKey($nom)) 'Manifeste incomplet'
    }
    foreach ($f in [IO.Directory]::GetFiles($Dossier)) {
        $nom = [IO.Path]::GetFileName($f)
        Exiger ($nom -eq 'SHA256SUMS.txt' -or $hashes.ContainsKey($nom)) 'Fichier étranger au kit'
    }
    Exiger ($hashes['Reference.exe'] -ne $hashes['Candidat.exe']) 'Les deux exécutables sont identiques'
    foreach ($nom in @('Reference.exe','Candidat.exe')) { Verifier-PE ([IO.Path]::Combine($Dossier,$nom)) }
    return $hashes
}

function Etat-Data([string]$Dossier) {
    $archives = 0
    $base = $false
    $etat = foreach ($f in ([IO.Directory]::GetFiles($Dossier) | Sort-Object)) {
        if ([IO.Path]::GetExtension($f) -notin @('.esm','.esp','.bsa','.nam')) { continue }
        $meta = Fichier-Local $f
        if ($meta.Name -eq 'FalloutNV.esm' -and $meta.Length -gt 0) { $base = $true }
        if ($meta.Extension -eq '.bsa' -and $meta.Length -gt 0) { $archives++ }
        '{0}|{1}|{2}|{3}' -f $meta.Name,$meta.Length,$meta.CreationTimeUtc.Ticks,$meta.LastWriteTimeUtc.Ticks
    }
    Exiger ($base -and $archives -gt 0) 'Data incomplet, FalloutNV.esm et archives BSA requis'
    return ($etat -join '|')
}

function Commande-Directe([string[]]$Tokens) {
    $mots = foreach ($token in $Tokens) {
        Exiger ($token -notmatch '["\r\n]') 'Guillemet ou retour à la ligne dans un argument'
        '"' + ($token -replace '(\\+)$','$1$1') + '"'
    }
    return ($mots -join ' ')
}

function Arguments-Moteur([string]$Jeu, [string]$Sauves, [string]$Angle, [string]$Tri) {
    $vue = $Angle.Split(' ')
    $options = @('--data',$Jeu,'--save-dir',$Sauves,'--sans-dlc','--day','5','--avance','0',
        '--ombres','256','--size','640','360','--screenshot','vue.png','--play','--cell','-18','0',
        '--radius','1','--camera','-73163','1312','8805','--look',$vue[0],$vue[1],'--heure','14',
        '--vent','0','--ciel','atmosphere','--commande','taa off','--commande','tm','--commande',"culling $Tri")
    return (Commande-Directe $options)
}

function Lire-Trace([string]$Log, [string]$Tri, [string]$Angle) {
    Exiger ($Log -notmatch 'panicked at|wgpu error|validation error|Plugin illisible|Textes du plugin illisibles|chargement de la carte impossible|Rendu hors écran impossible|commande inconnue|\[(Ordre|OrdreInitial|Pilote FSR|Ombre40)\]') 'Erreur moteur ou version instrumentée'
    $gpu = [regex]::Matches($Log,'(?m)^\[GPU\] [^\r\n]*\bRTX\s+5070\s+Ti\b[^\r\n]*? \((Vulkan|Dx12), DiscreteGpu\)\r?$')
    Exiger ($gpu.Count -eq 1) 'RTX 5070 Ti dédiée sous Vulkan ou Dx12 non confirmée'
    $cap = [regex]::Matches($Log,'(?m)^\[Main\] Capture enregistrée : vue\.png \((\d+) appels de dessin, (\d+)/(\d+) instances, (\d+) k triangles\)\.\r?$')
    Exiger ($cap.Count -eq 1 -and $Log.Contains('[Main] Zone chargée en ')) 'Zone ou capture absente'
    $g = $cap[0].Groups
    Exiger ([int]$g[1].Value -gt 0 -and [int]$g[2].Value -gt 0 -and [int]$g[2].Value -le [int]$g[3].Value -and [int]$g[4].Value -gt 0) 'Statistiques de scène incohérentes'
    $etat = if ($Tri -eq 'on') { 'activée.' } else { 'désactivée : tout est soumis au GPU.' }
    $lignes = $Log -split '\r?\n'
    # Une zone peut être chargée même quand une archive graphique a été ignorée.
    foreach ($archive in @('Meshes','Textures','Textures *2')) {
        $motif = '(?im)^\[VFS\] +\+ +Fallout(?:NV)? *- *' + $archive + '\.bsa \(\d+ dossiers, [1-9]\d* fichiers\)\r?$'
        Exiger ([regex]::IsMatch($Log,$motif)) 'Montage des archives graphiques non confirmé. Essai non concluant'
    }
    $zone = '(?m)^\[Main\] Zone chargée en [^\r\n]+? : [1-9]\d* références placées, [1-9]\d* modèles \(\d+ manquants\), [1-9]\d* sous-maillages, [1-9]\d* textures, 9 cellules de terrain,'
    Exiger ([regex]::Matches($Log,$zone).Count -eq 1) 'Modèles, textures ou terrain non confirmés. Essai non concluant'
    $vue = $Angle.Split(' ')
    $cadre = "[Main] Caméra : position [-73163.0, 1312.0, 8805.0], lacet $($vue[0])°, tangage $($vue[1])°."
    Exiger ($lignes -ccontains $cadre -and [regex]::Matches($Log,'(?m)^\[Main\] Caméra :').Count -eq 1) 'Caméra non confirmée. Essai non concluant'
    foreach ($message in @('[Console] taa off : Anticrénelage éteint.','[Console] tm : Interface masquée.',
        "[Console] culling $Tri : Élimination hors champ $etat")) {
        Exiger ($lignes -ccontains $message) 'TAA, interface ou culling non confirmés'
    }
    Exiger ([regex]::Matches($Log,'(?m)^\[Console\] (?:taa |tm |culling )').Count -eq 3) 'Commandes en double'
    return @{
        Carte = $gpu[0].Value.Trim()
        Api = $gpu[0].Groups[1].Value
        Stats = '{0},{1}/{2},{3}' -f $g[1].Value,$g[2].Value,$g[3].Value,$g[4].Value
    }
}

function Lire-Pixels([IO.Stream]$Flux, [int]$Largeur, [int]$Hauteur) {
    $entete = [byte[]]::new(26)
    Exiger ($Flux.Read($entete,0,26) -eq 26 -and [BitConverter]::ToString($entete,0,16) -eq '89-50-4E-47-0D-0A-1A-0A-00-00-00-0D-49-48-44-52') 'Fichier PNG attendu'
    Exiger ($entete[24] -eq 8 -and $entete[25] -eq 6) 'Capture RGBA8 attendue'
    $w = [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($entete,16))
    $h = [Net.IPAddress]::NetworkToHostOrder([BitConverter]::ToInt32($entete,20))
    Exiger ($w -eq $Largeur -and $h -eq $Hauteur) 'Dimensions de capture incorrectes'
    $Flux.Position = 0
    $opts = [Windows.Media.Imaging.BitmapCreateOptions]::PreservePixelFormat -bor [Windows.Media.Imaging.BitmapCreateOptions]::IgnoreColorProfile
    $img = [Windows.Media.Imaging.BitmapFrame]::Create($Flux,$opts,[Windows.Media.Imaging.BitmapCacheOption]::OnLoad)
    Exiger ($img.Format -eq [Windows.Media.PixelFormats]::Bgra32 -and $img.PixelWidth -eq $w -and $img.PixelHeight -eq $h) 'Décodage BGRA8 direct requis'
    $p = [byte[]]::new($w*$h*4)
    $img.CopyPixels($p,$w*4,0)
    $premier = [BitConverter]::ToUInt32($p,0) -band 0xffffff
    for ($i=4; $i -lt $p.Length; $i+=4) {
        if (([BitConverter]::ToUInt32($p,$i) -band 0xffffff) -ne $premier) { return ,$p }
    }
    Exiger $false 'Image RGB uniforme'
}

# Pour chaque canal, écart entre les deux intervalles de répétition disjoints.
# Un chevauchement vaut 0. Deux répétitions ne permettent aucune inférence statistique.
function Comparer-Pixels([byte[]]$A1,[byte[]]$A2,[byte[]]$B1,[byte[]]$B2) {
    $n = $A1.Length
    Exiger ($n -gt 0 -and $n%4 -eq 0 -and $n -eq $A2.Length -and $n -eq $B1.Length -and $n -eq $B2.Length) 'Tableaux de tailles incompatibles'
    $na = $nb = $ab = $ecart = $sup8 = $sup32 = $maxi = $alpha = $alphaFixe = 0
    for ($i=0; $i -lt $n; $i+=4) {
        $a = [BitConverter]::ToUInt32($A1,$i)
        $b = [BitConverter]::ToUInt32($B1,$i)
        $c = [BitConverter]::ToUInt32($A2,$i)
        $d = [BitConverter]::ToUInt32($B2,$i)
        if ($a -eq $b -and $a -eq $c -and $a -eq $d) { continue }
        if (($a -band 0xffffff) -ne ($c -band 0xffffff)) { $na++ }
        if (($b -band 0xffffff) -ne ($d -band 0xffffff)) { $nb++ }
        if (($a -band 0xffffff) -ne ($b -band 0xffffff)) { $ab++ }
        $m = 0
        for ($j=$i; $j -lt $i+4; $j++) {
            [int]$v = $A1[$j]; [int]$x = $A2[$j]; [int]$y = $B1[$j]; [int]$z = $B2[$j]
            if ($v -eq $x -and $v -eq $y -and $v -eq $z) { continue }
            $gap = [Math]::Max([Math]::Min($v,$x)-[Math]::Max($y,$z),[Math]::Min($y,$z)-[Math]::Max($v,$x))
            if ($j -eq $i+3) {
                $alpha++
                if ($gap -gt 0) { $alphaFixe++ }
            } elseif ($gap -gt $m) { $m = $gap }
        }
        if ($m -gt 0) { $ecart++ }
        if ($m -gt 8) { $sup8++ }
        if ($m -gt 32) { $sup32++ }
        if ($m -gt $maxi) { $maxi = $m }
    }
    $type = if ($na + $nb -gt 0) { 'variable' } elseif ($ab -gt 0) { 'différence stable' } else { 'identique' }
    return [pscustomobject]@{
        A = $na; B = $nb; AB = $ab; Hors = $ecart; Sup8 = $sup8; Sup32 = $sup32; Max = $maxi
        Alpha = $alpha; AlphaHors = $alphaFixe; RGB = $type
    }
}

function Nettoyer-Prise([string]$Dossier) {
    # Seul un répertoire de prise nouvellement créé peut entrer dans cette fonction.
    $null = Dossier-Local $Dossier
    foreach ($f in [IO.Directory]::GetFiles($Dossier)) {
        $null = Fichier-Local $f
        [IO.File]::Delete($f)
    }
    foreach ($sub in [IO.Directory]::GetDirectories($Dossier)) { Nettoyer-Prise $sub }
    [IO.Directory]::Delete($Dossier)
}

function Prendre-Image([string]$Executable,[string]$Repertoire,[string]$Jeu,[string]$Angle,[string]$Tri) {
    Exiger (![IO.Directory]::Exists($Repertoire)) 'Profil de prise déjà présent'
    $null = [IO.Directory]::CreateDirectory($Repertoire)
    try {
        $null = Dossier-Local $Repertoire
        foreach ($sub in @('Saves','Temp','AppData\Local','AppData\Roaming','Documents\My Games\FalloutNV\REngine')) {
            $null = [IO.Directory]::CreateDirectory("$Repertoire\$sub")
        }
        $ini = @('[Display]','iRenderScale=100','bFSR1=0','bTemporalAA=0','iTexMipMapSkip=0','iModelDetail=0')
        [IO.File]::WriteAllLines("$Repertoire\Documents\My Games\FalloutNV\REngine\Display.ini",[string[]]$ini,[Text.Encoding]::ASCII)
        $info = [Diagnostics.ProcessStartInfo]::new()
        $info.FileName = $Executable
        $info.WorkingDirectory = $Repertoire
        $info.Arguments = Arguments-Moteur $Jeu "$Repertoire\Saves" $Angle $Tri
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $info.StandardOutputEncoding = $utf8
        $info.StandardErrorEncoding = $utf8
        $vars = $info.EnvironmentVariables
        foreach ($key in @('FNV_DATA','FNV_ETUDE_ORDRE','FNV_ETUDE_INDIRECT','FNV_FSR_PILOTE','FNV_RAY_PILOTE','FNV_MOUV_FD',
            'WGPU_BACKEND','WGPU_DX12_COMPILER','VK_DRIVER_FILES','VK_ICD_FILENAMES','VK_INSTANCE_LAYERS','RUST_LOG')) {
            $vars.Remove($key)
        }
        $vars['USERPROFILE'] = $Repertoire
        $vars['HOME'] = $Repertoire
        $vars['HOMEDRIVE'] = $Repertoire.Substring(0,2)
        $vars['HOMEPATH'] = $Repertoire.Substring(2)
        $vars['APPDATA'] = "$Repertoire\AppData\Roaming"
        $vars['LOCALAPPDATA'] = "$Repertoire\AppData\Local"
        $vars['XDG_CONFIG_HOME'] = $vars['APPDATA']
        $vars['XDG_CACHE_HOME'] = $vars['LOCALAPPDATA']
        foreach ($key in @('TEMP','TMP','TMPDIR')) { $vars[$key] = "$Repertoire\Temp" }
        $processus = [Diagnostics.Process]::new()
        $processus.StartInfo = $info
        $demarre = $false
        try {
            $demarre = $processus.Start()
            Exiger $demarre 'Démarrage impossible'
            $sortie = $processus.StandardOutput.ReadToEndAsync()
            $erreurs = $processus.StandardError.ReadToEndAsync()
            if (!$processus.WaitForExit($Delai*1000)) {
                Exiger $false 'Délai de prise dépassé'
            }
            Exiger ($processus.ExitCode -eq 0) 'Sortie moteur en erreur'
            $journal = $sortie.GetAwaiter().GetResult() + [Environment]::NewLine + $erreurs.GetAwaiter().GetResult()
        } finally {
            try {
                if ($demarre -and !$processus.HasExited) { $processus.Kill(); $null = $processus.WaitForExit(5000) }
            } finally { $processus.Dispose() }
        }
        $mesure = Lire-Trace $journal $Tri $Angle
        $f = Fichier-Local "$Repertoire\vue.png"
        Exiger ($f.Length -lt 4MB) 'Taille de capture inattendue'
        $stream = [IO.File]::OpenRead($f.FullName)
        try { $mesure['Pixels'] = Lire-Pixels $stream 640 360 } finally { $stream.Dispose() }
        return $mesure
    } finally { Nettoyer-Prise $Repertoire }
}

function Doit-Echouer([scriptblock]$Essai) {
    $initial = $script:raison
    $refuse = $false
    try { $null = & $Essai } catch { $refuse = $true }
    $script:raison = $initial
    Exiger $refuse 'Un contrôle négatif a été accepté'
}

function Test-Synthetique {
    $mot = Commande-Directe @('D:\Jeux [été]\Data','E:\Éléonore\')
    Exiger ($mot -ceq '"D:\Jeux [été]\Data" "E:\Éléonore\\"') 'Arguments Unicode'
    Doit-Echouer { Commande-Directe @('a"b') }
    $trace = @('[GPU] NVIDIA GeForce RTX 5070 Ti (Vulkan, DiscreteGpu)',
        '[VFS]   + Fallout - Meshes.bsa (10 dossiers, 123 fichiers)',
        '[VFS]   + FALLOUT - TEXTURES.BSA (1 dossiers, 97 fichiers)',
        '[VFS]   + Fallout - Textures2.bsa (5 dossiers, 40 fichiers)',
        '[Main] Zone chargée en 1.2s : 2519 références placées, 351 modèles (0 manquants), 644 sous-maillages, 398 textures, 9 cellules de terrain, 67 couches peintes.',
        '[Main] Caméra : position [-73163.0, 1312.0, 8805.0], lacet 17°, tangage -6°.',
        '[Console] taa off : Anticrénelage éteint.',
        '[Console] tm : Interface masquée.','[Console] culling on : Élimination hors champ activée.',
        '[Main] Capture enregistrée : vue.png (345 appels de dessin, 3732/13155 instances, 624 k triangles).') -join [Environment]::NewLine
    $a = Lire-Trace $trace 'on' '17 -6'
    $autre = $trace.Replace('Vulkan','Dx12').Replace('culling on','culling off').Replace('activée.','désactivée : tout est soumis au GPU.')
    $b = Lire-Trace $autre 'off' '17 -6'
    Exiger ($a.Stats -eq '345,3732/13155,624' -and $a.Api -eq 'Vulkan' -and $b.Api -eq 'Dx12') 'Lecture des statistiques'
    Doit-Echouer { Lire-Trace $trace 'off' '17 -6' }
    Doit-Echouer { Lire-Trace $trace 'on' '77 -12' }
    Doit-Echouer { Lire-Trace ($trace.Replace('Textures2.bsa','Autre.bsa')) 'on' '17 -6' }
    Doit-Echouer { Lire-Trace ($trace.Replace('398 textures','0 textures')) 'on' '17 -6' }
    Doit-Echouer { Lire-Trace ($trace.Replace('5070','4070')) 'on' '17 -6' }
    Doit-Echouer { Lire-Trace ($trace.Replace('3732/','0/')) 'on' '17 -6' }
    Doit-Echouer { Lire-Trace ($trace + ' Plugin illisible') 'on' '17 -6' }
    $couleur = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAEUlEQVR4nGPgFlP8r2PulAIACPkCSz/qpv0AAAAASUVORK5CYII='
    $noir = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAC0lEQVR4nGNggAIAAAkAAftSuKkAAAAASUVORK5CYII='
    $s = [IO.MemoryStream]::new([Convert]::FromBase64String($couleur))
    try {
        $p = Lire-Pixels $s 2 1
        Exiger (($p -join ',') -eq '33,22,11,255,66,55,44,100') 'Ordre BGRA ou prémultiplication'
        Exiger ((Comparer-Pixels $p $p $p $p).RGB -eq 'identique') 'Identité'
    } finally { $s.Dispose() }
    $s = [IO.MemoryStream]::new([Convert]::FromBase64String($noir))
    try { Doit-Echouer { Lire-Pixels $s 2 1 } } finally { $s.Dispose() }
    $a1 = [byte[]](0,5,7,255, 0,0,0,255, 9,0,0,255, 0,0,0,255, 0,0,0,255, 0,0,0,255)
    $a2 = $a1.Clone(); $a2[0] = 2; $a2[1] = 6; $a2[2] = 9
    $b1 = [byte[]](2,5,6,255, 0,0,8,255, 0,0,0,255, 0,32,0,255, 33,0,0,255, 0,0,0,0)
    $b2 = $b1.Clone(); $b2[0] = 4; $b2[1] = 8; $b2[2] = 7
    $delta = Comparer-Pixels $a1 $a2 $b1 $b2
    Exiger ($delta.A -eq 1 -and $delta.B -eq 1 -and $delta.AB -eq 5 -and $delta.Hors -eq 4 -and $delta.Sup8 -eq 3 -and $delta.Sup32 -eq 1 -and $delta.Max -eq 33 -and $delta.AlphaHors -eq 1) 'Intervalles, seuils et alpha'
    Exiger ((Comparer-Pixels $a1 $a1 $b1 $b1).RGB -eq 'différence stable') 'Différence stable'
}

function Ecrire-Bilan([string]$Texte) {
    Write-Host $Texte
    if ($rapport) { [IO.File]::AppendAllText($rapport, $Texte + [Environment]::NewLine, $utf8) }
}

try {
    Add-Type -AssemblyName PresentationCore
    $etape = 'Autotest synthétique'
    Test-Synthetique
    Write-Host 'Autotest réussi.'
    if ($AutoTest) { exit 0 }
    $etape = 'Vérification du kit'
    $kit = Dossier-Local $PSScriptRoot
    Exiger ([IO.Path]::GetFileName($PSCommandPath) -eq 'Controle-5070.ps1') 'Utiliser le script du kit'
    $hashes = Verifier-Kit $kit
    $exe = @{ A = "$kit\Reference.exe"; B = "$kit\Candidat.exe" }
    Write-Host 'SHA-256 et en-têtes Windows x64 vérifiés.'
    if ($Verifier) { exit 0 }

    $etape = 'Préparation locale'
    if (!$Data) { $Data = Read-Host 'Dossier Data local du jeu' }
    $jeu = Dossier-Local ($Data.Trim().Trim('"'))
    $comparer = [StringComparison]::OrdinalIgnoreCase
    Exiger (!("$kit\").StartsWith("$jeu\",$comparer) -and !("$jeu\").StartsWith("$kit\",$comparer)) 'Choisir un kit séparé de Data'
    if ($env:USERPROFILE) {
        $habituel = [IO.Path]::Combine($env:USERPROFILE,'Documents\My Games\FalloutNV')
        Exiger (!("$kit\").StartsWith("$habituel\",$comparer)) 'Kit dans le profil FalloutNV habituel'
    }
    $initial = Etat-Data $jeu
    $nomLot = 'Essai-' + [Guid]::NewGuid().ToString('N').Substring(0,12)
    $lot = "$kit\$nomLot"
    Exiger (![IO.Directory]::Exists($lot)) 'Dossier de résultats déjà présent'
    $null = [IO.Directory]::CreateDirectory($lot)
    $null = Dossier-Local $lot
    $rapport = "$lot\Bilan-5070.txt"
    [IO.File]::WriteAllText($rapport,'',[Text.UTF8Encoding]::new($true))
    Write-Host "Bilan local dans .\$nomLot\Bilan-5070.txt"
    Ecrire-Bilan ('A ' + $hashes['Reference.exe'])
    Ecrire-Bilan ('B ' + $hashes['Candidat.exe'])
    Ecrire-Bilan '640x360 natif, TAA désactivé, 230400 pixels, caméra -73163 1312 8805, 14 h, jour 5.'
    Ecrire-Bilan 'Statistiques par prise dans cet ordre A1 B1 A2 B2 (appels, instances soumises/total, milliers de triangles).'
    $carte = $null
    $revue = 0
    $index = 0
    foreach ($angle in $angles) {
        foreach ($tri in @('on','off')) {
            $index++
            $prises = @{}
            $stats = @()
            foreach ($id in $ordre) {
                $etape = "Série $index/6, vue $angle, culling $tri, prise $id"
                Write-Host $etape
                $m = Prendre-Image ($exe[$id.Substring(0,1)]) "$lot\$index-$id" $jeu $angle $tri
                Exiger ((Etat-Data $jeu) -ceq $initial) 'Les métadonnées de Data ont changé'
                if (!$carte) {
                    $carte = $m.Carte
                    Ecrire-Bilan ('RTX 5070 Ti, ' + $m.Api)
                }
                Exiger ($m.Carte -ceq $carte) 'GPU ou API différents entre deux prises'
                $prises[$id] = $m.Pixels
                $stats += $m.Stats
            }
            $etape = "Comparaison $index/6"
            $d = Comparer-Pixels $prises.A1 $prises.A2 $prises.B1 $prises.B2
            $stable = @($stats | Select-Object -Unique).Count -eq 1
            if (!$stable -or $d.RGB -ne 'identique' -or $d.Alpha -ne 0) { $revue++ }
            Ecrire-Bilan ("Vue $angle | culling $tri | Stats stables $stable | " + ($stats -join '  '))
            Ecrire-Bilan ("RGB {0} | A1/A2 {1} B1/B2 {2} A1/B1 {3} | hors {4} >8 {5} >32 {6} max {7} | alpha {8} hors {9}" -f $d.RGB,$d.A,$d.B,$d.AB,$d.Hors,$d.Sup8,$d.Sup32,$d.Max,$d.Alpha,$d.AlphaHors)
        }
    }
    $etape = 'Vérification finale'
    $fin = Verifier-Kit $kit
    foreach ($nom in $hashes.Keys) { Exiger ($fin[$nom] -eq $hashes[$nom]) 'Kit modifié pendant les prises' }
    Ecrire-Bilan "24 prises valides, $revue série(s) sur 6 à examiner."
    if ($revue) { exit 3 }
    exit 0
} catch {
    $erreur = "Contrôle incomplet. $etape. $raison."
    Write-Host $erreur
    if ($rapport) { [IO.File]::AppendAllText($rapport,$erreur + [Environment]::NewLine,$utf8) }
    exit 1
}

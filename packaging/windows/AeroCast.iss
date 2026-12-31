[Setup]
; Keep this ID, install mode and directory stable across versions.
AppId=io.aerocast.AeroCast
AppName=AeroCast
AppVersion={#Version}
AppPublisher=AeroCast contributors
AppPublisherURL=https://github.com/accolver/aerocast
DefaultDirName={localappdata}\Programs\AeroCast
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
DisableDirPage=auto
CloseApplications=yes
RestartApplications=no
UninstallDisplayIcon={app}\AeroCast.ico
SetupIconFile={#Icon}
OutputBaseFilename=AeroCast-{#Version}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
#ifdef Signed
SignTool=authenticode
SignedUninstaller=yes
#endif

[Files]
Source: "{#Bin}\aerocast.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\aerocast-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\aerocast-browser-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Icon}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\AeroCast"; Filename: "{app}\aerocast-daemon.exe"; IconFilename: "{app}\AeroCast.ico"

[Run]
Filename: "{app}\aerocast-daemon.exe"; Description: "Start AeroCast"; Flags: nowait postinstall skipifsilent

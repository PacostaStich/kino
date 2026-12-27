#define MyAppName "Kino"
#define MyAppVersion "0.1.5"
#define MyAppPublisher "PacostaStich"
#define MyAppURL "https://github.com/PacostaStich/kino"
#define MyAppExeName "kino.exe"

[Setup]
AppId={{A3E9B7D1-6C42-4F8A-9E15-3B7D2C8F0A11}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=Kino-{#MyAppVersion}-setup
SetupIconFile=..\assets\kino-icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
#ifdef FFMPEG_DIR
Source: "{#FFMPEG_DIR}\bin\avcodec-*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#FFMPEG_DIR}\bin\avformat-*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#FFMPEG_DIR}\bin\avutil-*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#FFMPEG_DIR}\bin\swresample-*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#FFMPEG_DIR}\bin\swscale-*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#FFMPEG_DIR}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.ffmpeg.txt"; Flags: ignoreversion skipifsourcedoesntexist
#endif

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

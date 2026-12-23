; ShredForge installer (Inno Setup 6).
; Installs for the current user only: no administrator rights are needed, and
; the Explorer menu entry is registered under HKCU by the program itself.

#ifndef AppVersion
  #define AppVersion "1.2.0"
#endif
; Where cargo put the EXE and the icon (scripts\package.ps1 passes both).
#ifndef ExeDir
  #define ExeDir "..\target\release"
#endif
#ifndef IcoFile
  #define IcoFile "..\target\shredforge.ico"
#endif

[Setup]
AppId={{6F2C9D4E-1B7A-4E3F-9C55-2A8D0E7B41C9}
AppName=ShredForge
AppVersion={#AppVersion}
AppVerName=ShredForge {#AppVersion}
AppPublisher=Zheer Khalid
AppPublisherURL=https://zheer.dev
AppSupportURL=https://github.com/zheerkhalid/shredforge
AppUpdatesURL=https://github.com/zheerkhalid/shredforge/releases
DefaultDirName={localappdata}\Programs\ShredForge
DefaultGroupName=ShredForge
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=ShredForge-Setup
SetupIconFile={#IcoFile}
UninstallDisplayIcon={app}\ShredForge.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
LicenseFile=..\LICENSE
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Zheer Khalid (zheer.dev)
VersionInfoDescription=ShredForge Setup

[Tasks]
Name: "contextmenu"; Description: "Add ""Shred with ShredForge"" to the Explorer right-click menu"; GroupDescription: "Explorer:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#ExeDir}\ShredForge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; DestName: "CHANGELOG.txt"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\docs\HOW-IT-WORKS.md"; DestDir: "{app}"; DestName: "HOW-IT-WORKS.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\ShredForge"; Filename: "{app}\ShredForge.exe"
Name: "{group}\How ShredForge works"; Filename: "{app}\HOW-IT-WORKS.txt"
Name: "{group}\Uninstall ShredForge"; Filename: "{uninstallexe}"
Name: "{autodesktop}\ShredForge"; Filename: "{app}\ShredForge.exe"; Tasks: desktopicon

[Run]
; The program writes the menu entry itself (HKCU\Software\Classes), the same
; way its Settings page does.
Filename: "{app}\ShredForge.exe"; Parameters: "--register-menu"; Flags: runhidden; Tasks: contextmenu
Filename: "{app}\ShredForge.exe"; Description: "{cm:LaunchProgram,ShredForge}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Scheduled jobs must not outlive the program.
Filename: "{app}\ShredForge.exe"; Parameters: "--remove-schedules"; Flags: runhidden; RunOnceId: "RemoveSchedules"
; Remove the menu entry however it was added (installer task or Settings).
Filename: "{app}\ShredForge.exe"; Parameters: "--unregister-menu"; Flags: runhidden; RunOnceId: "ShredForgeMenu"

[Registry]
; A "offer again at next sign-in" entry must not outlive the program.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\RunOnce"; ValueType: none; ValueName: "ShredForgePending"; Flags: dontcreatekey uninsdeletevalue

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\ShredForge\inbox"
Type: files; Name: "{localappdata}\ShredForge\pending.json"

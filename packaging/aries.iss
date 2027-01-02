; Per-user Inno Setup installer for Aries (NO administrator rights required)
#define MyAppName "Aries"
#ifndef AriesExe
  #define AriesExe AddBackslash(SourcePath) + "..\target\release\aries.exe"
#endif
; Read the version from the binary built by Cargo's build script.
#define MyAppVersion GetVersionNumbersString(AriesExe)
#if MyAppVersion == ""
  #error Could not read Aries version from the release executable
#endif
#define MyAppPublisher "Aries Contributors"
#define MyAppExeName "aries.exe"

[Setup]
AppId={{8F9B3C1E-2D4A-4B8E-9C7A-1E5F0A2B3C4D}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\Aries
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputBaseFilename=AriesSetup-{#MyAppVersion}-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Files]
Source: "{#AriesExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\aries.example.toml"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "ui"
Name: "{userstartup}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "ui"; Tasks: startup

[Tasks]
Name: "startup"; Description: "Start Aries when I sign in"; Flags: unchecked

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "ui"; Description: "Launch Aries"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/IM aries.exe /F"; Flags: runhidden; RunOnceId: "StopAries"

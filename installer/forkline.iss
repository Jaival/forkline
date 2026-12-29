; Installer for one user, without administrator rights (Inno Setup 6.6 or later).
; Build the app first; see "Installer" in README.md. The version comes from
; forkline.exe.
#define AppExe AddBackslash(SourcePath) + "..\target\release\forkline.exe"
#define AppVersion GetFileProductVersion(AppExe)

[Setup]
; Windows knows the app by this id. With another id, an update would install a
; second copy.
AppId={{2B8538F6-AE94-479B-ADF4-7BB0F1277E33}
AppName=Forkline
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
WizardStyle=modern dynamic
SetupIconFile=..\crates\fl-app\resources\forkline.ico
UninstallDisplayIcon={app}\forkline.exe
PrivilegesRequired=lowest
; Windows 11, 64 bit.
MinVersion=10.0.22000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; %LOCALAPPDATA%\Programs\Forkline. The data is in %LOCALAPPDATA%\Forkline;
; Setup and the uninstaller do not touch it.
DefaultDirName={autopf}\Forkline
DisableProgramGroupPage=yes
; A running release build holds it (instance.rs of fl-win). Closing its window
; only hides it, so Setup cannot close the app itself.
AppMutex=ForklineRunning
CloseApplications=no
Compression=lzma2
SolidCompression=yes
OutputDir=..\target\installer
OutputBaseFilename=forkline-{#AppVersion}-setup

[Messages]
SetupAppRunningError=Forkline is running.%n%nRight-click its icon in the system tray and choose Quit. Then click OK to continue, or Cancel to exit.
UninstallAppRunningError=Forkline is running.%n%nRight-click its icon in the system tray and choose Quit. Then click OK to continue, or Cancel to exit.

[Files]
; Also replaces a build with the same version.
Source: "{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
; Made by cargo-about.
Source: "..\target\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Forkline"; Filename: "{app}\forkline.exe"

[Run]
Filename: "{app}\forkline.exe"; Description: "{cm:LaunchProgram,Forkline}"; Flags: nowait postinstall skipifsilent

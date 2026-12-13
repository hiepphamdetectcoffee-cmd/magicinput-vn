; Trình cài đặt Windows cho MagicInput VN (Inno Setup 6). Tác giả: Hiệp Phạm.
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\magicinput-vn.exe"
#endif

[Setup]
AppId={{6F3B0C52-8E1A-4D7B-9C0E-5A1D2B7E4F90}
AppName=MagicInput VN
AppVersion={#AppVersion}
AppPublisher=Hiệp Phạm
AppPublisherURL=https://github.com/hiepphamdetectcoffee-cmd/magicinput-vn
DefaultDirName={autopf}\MagicInput VN
DefaultGroupName=MagicInput VN
DisableProgramGroupPage=yes
OutputDir=..\..\dist
OutputBaseFilename=MagicInputVN-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
LicenseFile=..\..\LICENSE
UninstallDisplayIcon={app}\magicinput-vn.exe

[Languages]
Name: "vi"; MessagesFile: "Vietnamese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "firewall"; Description: "Mở tường lửa cho MagicInput VN (TCP 47820, UDP 47821)"; GroupDescription: "Mạng:"; Check: IsAdminInstallMode

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\MagicInput VN"; Filename: "{app}\magicinput-vn.exe"
Name: "{autodesktop}\MagicInput VN"; Filename: "{app}\magicinput-vn.exe"; Tasks: desktopicon

[Run]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""MagicInput VN"" dir=in action=allow program=""{app}\magicinput-vn.exe"" remoteip=localsubnet enable=yes"; Flags: runhidden; Tasks: firewall; Check: IsAdminInstallMode
Filename: "{app}\magicinput-vn.exe"; Description: "{cm:LaunchProgram,MagicInput VN}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""MagicInput VN"""; Flags: runhidden; RunOnceId: "DelFirewall"

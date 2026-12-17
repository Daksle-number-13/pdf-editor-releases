; DAKSLE PDF 편집기 설치 프로그램 (NSIS 3)
; 빌드: makensis -DVERSION=0.2.0 installer/setup.nsi  (저장소 루트에서)
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
; 실행 파일 위치 (기본: 리눅스 교차 빌드, GitHub Actions(MSVC)에서는 -DEXEPATH=..\target\release\pdf-editor.exe)
!ifndef EXEPATH
  !define EXEPATH "..\target\x86_64-pc-windows-gnu\release\pdf-editor.exe"
!endif
!define APPNAME   "DAKSLE PDF Editor"
!define DISPNAME  "DAKSLE PDF 편집기"
!define EXENAME   "pdf-editor.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\DAKSLE PDF Editor"
!define ROOT      ".."

Name "${DISPNAME}"
OutFile "${ROOT}\target\DAKSLE-PDF-Editor-Setup-${VERSION}.exe"
; 관리자 권한 없이 현재 사용자용으로 설치 (경로는 설치 중 바꿀 수 있음)
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\DAKSLE PDF Editor"
InstallDirRegKey HKCU "${UNINSTKEY}" "InstallLocation"
BrandingText "DAKSLE PDF Editor ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1042 "ProductName" "${DISPNAME}"
VIAddVersionKey /LANG=1042 "FileDescription" "${DISPNAME} 설치 프로그램"
VIAddVersionKey /LANG=1042 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1042 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1042 "LegalCopyright" "DAKSLE"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"

!define MUI_ICON   "${ROOT}\assets\app.ico"
!define MUI_UNICON "${ROOT}\assets\app.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXENAME}"
!define MUI_FINISHPAGE_RUN_TEXT "지금 ${DISPNAME} 실행"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirLeave
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"

!macro CloseApp
  ; 실행 중이면 닫기. 앱 안에서 업데이트할 때는 앱이 스스로 저장하고 닫히도록 잠시 기다림
  ${If} ${Silent}
    Sleep 1500
  ${EndIf}
  nsExec::Exec 'taskkill /IM ${EXENAME} /F'
  Pop $0
  Sleep 300
!macroend

Section "프로그램 (필수)" SecMain
  SectionIn RO
  !insertmacro CloseApp
  SetOutPath "$INSTDIR"
  File "${EXEPATH}"
  File "/oname=사용설명서.md" "${ROOT}\README.md"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${DISPNAME}.lnk" "$INSTDIR\${EXENAME}"

  ; 제어판 '프로그램 제거' / 설정 '설치된 앱'에 등록
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayName" "${DISPNAME}"
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr   HKCU "${UNINSTKEY}" "Publisher" "DAKSLE"
  WriteRegStr   HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\${EXENAME},0"
  WriteRegStr   HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr   HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr   HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" "$0"
SectionEnd

Section "바탕화면 바로가기" SecDesktop
  CreateShortcut "$DESKTOP\${DISPNAME}.lnk" "$INSTDIR\${EXENAME}"
SectionEnd

Section ".pdf 파일 연결 (연결 프로그램 목록에 추가)" SecAssoc
  ; 기본 PDF 프로그램을 바꾸지는 않고 '연결 프로그램' 목록에만 추가 (현재 사용자만)
  WriteRegStr HKCU "Software\Classes\DakslePdfEditor.pdf" "" "PDF 문서"
  WriteRegStr HKCU "Software\Classes\DakslePdfEditor.pdf\DefaultIcon" "" '"$INSTDIR\${EXENAME}",0'
  WriteRegStr HKCU "Software\Classes\DakslePdfEditor.pdf\shell\open\command" "" '"$INSTDIR\${EXENAME}" "%1"'
  WriteRegStr HKCU "Software\Classes\Applications\${EXENAME}\shell\open\command" "" '"$INSTDIR\${EXENAME}" "%1"'
  WriteRegStr HKCU "Software\Classes\Applications\${EXENAME}\SupportedTypes" ".pdf" ""
  WriteRegStr HKCU "Software\Classes\Applications\${EXENAME}" "FriendlyAppName" "${DISPNAME}"
  WriteRegNone HKCU "Software\Classes\.pdf\OpenWithProgids" "DakslePdfEditor.pdf"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

; 고른 폴더에 쓸 수 있는지 미리 확인 (관리자 권한 없이 설치하므로 Program Files 등은 불가)
Function DirLeave
  ClearErrors
  CreateDirectory "$INSTDIR"
  FileOpen $0 "$INSTDIR\.write-test" w
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION|MB_OK "이 폴더에는 관리자 권한 없이 설치할 수 없습니다.$\r$\n$\r$\n$INSTDIR$\r$\n$\r$\n다른 폴더(예: C:\Tools\DAKSLE PDF Editor)를 골라 주세요."
    Abort
  ${EndIf}
  FileClose $0
  Delete "$INSTDIR\.write-test"
FunctionEnd

; 이미 설치된 상태에서 다시 설치(업그레이드)할 때: 바탕화면 바로가기를 지웠으면 다시 만들지 않음
Function .onInit
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ${If} $0 != ""
    ${IfNot} ${FileExists} "$DESKTOP\${DISPNAME}.lnk"
      !insertmacro UnselectSection ${SecDesktop}
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ; 앱 안의 '지금 업데이트'는 /S(조용히 설치)로 실행함 → 설치가 끝나면 앱을 다시 띄움
  ${If} ${Silent}
    Exec '"$INSTDIR\${EXENAME}"'
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro CloseApp
  Delete "$INSTDIR\${EXENAME}"
  Delete "$INSTDIR\사용설명서.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${DISPNAME}.lnk"
  Delete "$DESKTOP\${DISPNAME}.lnk"
  DeleteRegKey HKCU "Software\Classes\DakslePdfEditor.pdf"
  DeleteRegKey HKCU "Software\Classes\Applications\${EXENAME}"
  DeleteRegValue HKCU "Software\Classes\.pdf\OpenWithProgids" "DakslePdfEditor.pdf"
  DeleteRegKey HKCU "${UNINSTKEY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ; 설정(%APPDATA%\DAKSLE PDF Editor)은 다시 설치할 때를 위해 남겨 둠
SectionEnd

# Korean strings (default language, embedded in the binary).
# Format: key = value, one line per key; lines starting with # are comments; \n in a value is a line break.
# {0} {1} … are filled in by the program; keep them when translating.
# To add a language, copy this file to src/i18n/<lang>.ftl (e.g. en.ftl) and translate the values;
#   it is used when LANG or NPC_LANG=<lang>. Missing keys fall back to Korean.
# Do not translate the confirmation words (FLASH, RESTORE, UNLOCK).
lang-name = 한국어

# --- App ---
app-lineageos-title = 네이버페이 커넥트 · LineageOS 설치

# --- Screen ---
ui-steps = 진행 절차
ui-tools = 도구
ui-run = 실행
ui-back = 뒤로
ui-quit = 종료
ui-main-hint = 번호를 누르면 그 단계의 설명과 실행 메뉴가 나옵니다 (Enter 없이 바로). 실행 기록은 터미널 스크롤로 다시 볼 수 있습니다.
ui-running-hint = 중단하려면 Esc 또는 Ctrl+C (확인 후 안전한 지점에서 멈춥니다)
ui-press-any = 아무 키나 누르면 처음 화면으로 돌아갑니다
ui-press-enter-exit = Enter 를 누르면 창을 닫습니다
ui-ctrl-c-again = 2초 안에 Ctrl+C 를 한 번 더 누르면 종료합니다
ui-next = 다음 단계
ui-all-done = 모든 단계 완료
ui-auto-connect = 기기가 연결돼 있지 않아 먼저 연결합니다
ui-need-backup = 쓸 수 있는 백업이 없습니다. '백업' 단계를 먼저 실행하세요
ui-need-build = 이 백업으로 만든 빌드가 없습니다. '빌드' 단계를 먼저 실행하세요
menu-status = 현재 상태
common-yes = 예
common-no = 아니오
ask-enter = Enter = {0}
ask-input = 입력 후 Enter · Esc 취소
ask-cancel = 취소
ask-confirm = 확인
ask-none = (없음)
ask-toggle-hint = 숫자를 누르면 그 항목을 켜고 끕니다 · Enter 로 확인
ask-type-word = 계속하려면 {0} 을(를) 입력하고 Enter
cancel-title = 중단
cancel-body = 지금 단계를 중단할까요? 기기에 쓰는 중이면 지금 쓰는 부분을 끝낸 뒤 멈춥니다. 쓰기 도중 멈춘 경우에도 '순정으로 되돌리기' 로 복구할 수 있습니다.
job-done = ✓ 완료
job-failed = ✗ 실패:
job-stopped = – 중단됨:
job-cancelled = 사용자가 중단했습니다
job-cancel-requested = 중단 요청됨 — 안전한 지점에서 멈춥니다
job-logfile = 자세한 기록: {0} (문제가 있으면 이 파일을 첨부해 주세요)
job-eta = 남은 시간 {0}
prepare-done = 준비 완료

# --- Steps ---
step-prepare = 준비
step-connect = 기기 연결
step-backup = 백업
step-build = 빌드
step-install = 설치
menu-restore = 순정으로 되돌리기
los-menu-diag = 부팅 문제 진단

step-connect-desc = 기기를 PC 에 연결하고 BootROM + Download Agent 상태로 만듭니다 (eMMC 에는 쓰지 않음). 실행하면 연결 방법이 화면에 나옵니다.\nLinux 에서 USB 권한이 없으면 실행 중에만 쓰는 임시 규칙을, Windows 에서 드라이버가 없으면 WinUSB 설치(Zadig)를 안내합니다.\n연결은 이후 단계에서 계속 씁니다. 다른 단계에서 연결이 필요하면 자동으로 이 과정을 먼저 합니다.
step-backup-desc = 기기의 eMMC 전체(USER 영역 + boot1·boot2)를 backup/<시각>/ 에 저장합니다. 기기에는 아무것도 쓰지 않습니다. 이 기기의 백업이 이미 있으면 그대로 씁니다.\nuserdata(개인 데이터)는 고를 수 있습니다. 빼도 파티션 복구는 됩니다(공장 초기화 상태로).\n이 폴더는 순정으로 돌아가는 유일한 수단입니다. 다른 곳에도 복사해 두고, 다른 사람과 공유하지 마세요.\n다만 RPMB·보안 요소·결제 키는 백업에 들어가지 않습니다. 되돌려도 결제 기능이 돌아오지 않을 수 있습니다.
menu-restore-desc = 이 기기의 백업으로 순정 상태를 되돌립니다. 부팅이 안 될 때도 됩니다.\n기본: 파티션 표, super, boot, vbmeta, dtbo, vendor_boot, init_boot, md_udc, misc, metadata 중 백업에 있는 것을 백업 내용으로 쓰고 userdata 는 비웁니다(공장 초기화). 백업에 userdata 가 있으면 그대로 되돌릴 수도 있습니다.\n모든 기록은 다시 읽어 확인하며, 쓰기 전에 확인 문구(RESTORE)를 입력합니다.

los-prepare-desc = 네이버페이 커넥트(Npay_connect, MediaTek MT6768) 전용입니다. 다른 기기에 쓰지 마세요. 이 프로그램은 어떠한 보증도 하지 않습니다.\n\n결제 단말입니다. RPMB·보안 요소·결제 키는 백업에 들어가지 않으므로, 한 번 설치하면 결제 기능을 되살리지 못할 수 있습니다. 여유 기기에만 쓰세요.\n\n처음 화면의 절차를 차례대로 진행합니다. Enter 를 누르면 아직 끝나지 않은 첫 단계를 실행하고, 번호로 원하는 단계를 골라 실행할 수도 있습니다.\n\n이 단계: 기기 연결에 필요한 Download Agent 와 payload 를 downloads/ 에 받고 SHA-256 으로 확인합니다. LineageOS GSI 와 Magisk 는 빌드 단계에서 받습니다. 기기는 아직 필요 없습니다.
los-build-desc = 설치 이미지를 만듭니다 (기기 불필요). 먼저 종류를 고릅니다:\n· Magisk — 루팅(Magisk 최신 버전) + 루팅 숨기기: Zygisk·DenyList 를 켜 두고, 루트 권한을 주지 않은 앱에는 루팅을 자동으로 숨깁니다. Magisk 앱도 첫 부팅 때 자동 설치. 그다음 함께 넣을 것을 고릅니다(숫자로 켜고 끄기): microG, Shizuku Next(앱), LED 컨트롤 앱\n· vanilla — 루트 없음\n최신 LineageOS GSI(약 1 GB)와 최신 Magisk 를 downloads/ 에 받고(이미 받았으면 확인만), 백업한 순정 vendor·odm 과 합쳐 만듭니다.\n· GSI 가 순정 vendor 를 지원하는지(vendor 의 SELinux 버전 매핑, VNDK) 확인, vendor·boot 의 fstab 수정, dm-verity 를 끈 vbmeta 를 로컬 키로 서명\n· 순정 super 에 들어가지 않으면 super 를 키웁니다 (userdata 가 그만큼 줄고, 복구하면 원래대로)\n같은 백업·최신 GSI·최신 Magisk·같은 종류로 만든 빌드가 있으면 다시 만들지 않습니다. 결과: output/lineageos-<버전>[-magisk]-<시각>/
los-install-desc = 빌드를 기기에 씁니다: (필요하면) 파티션 표, super, boot, vbmeta, metadata·userdata 비우기.\n기기의 앱과 데이터가 모두 지워집니다. 부트로더는 건드리지 않습니다. 쓰기 전에 확인 문구(FLASH)를 입력하고, 쓴 내용은 모두 다시 읽어 확인한 뒤 재부팅합니다.\n첫 부팅은 5~10분 걸릴 수 있습니다. 구글 앱(GApps)은 포함하지 않습니다.
los-menu-diag-desc = 설치 후 부팅이 안 될 때 씁니다. 기기에는 아무것도 쓰지 않습니다.\n어디까지 부팅했는지(1단계 마운트, /data 포맷), 들어 있는 빌드, 순정 recovery 로그(last_kmsg)를 읽어 output/diag/ 에 저장합니다.\n로그를 남기려면: 재부팅되는 순간 초기화 버튼을 눌러 순정 recovery 로 들어간 뒤(데이터 삭제는 고르지 말고) 재부팅으로 나온 다음, 전원을 뽑고 진단을 실행하세요.

# --- Status ---
status-os = PC: {0} · 폴더 {1}
status-free = 여유 공간: {0}
status-backups = 백업 {0}개 · 최근: {1}
status-no-backup = 백업 없음 ('백업' 단계에서 만듭니다)
status-connected = 기기: 연결됨 (BootROM + Download Agent)
status-not-connected = 기기: 아직 연결 안 함
los-status-gsi-yes = LineageOS {0} GSI: 받아 둠
los-status-gsi-no = LineageOS {0} GSI: 아직 안 받음 ('빌드' 단계에서 받습니다, 약 1.2 GB)
los-status-build = 최근 빌드: {0}
backup-space-low = 여유 공간이 {0} 뿐인데 이 백업에는 최대 {1} 가 필요합니다. 모자라면 중간에 멈추며, 공간을 비운 뒤 이어서 할 수 있습니다
space-low = 여유 공간이 부족할 수 있습니다 ({0}). 백업에 eMMC 크기만큼(userdata 를 빼면 훨씬 적게) 필요하고, 빌드 결과물도 따로 자리를 차지합니다.
connect-no-backup = 이 기기의 백업이 아직 없습니다. 다음 '백업' 단계에서 만듭니다.

# --- Device state ---
device-label = 기기
device-none = 연결 안 됨
device-preloader = 프리로더 모드
device-brom = BootROM 모드
device-fastboot = fastboot 모드
device-multiple = 여러 대 연결됨
device-multiple-body = MediaTek 장치가 둘 이상 연결돼 있습니다. 설치할 기기 하나만 남기고 나머지는 뽑으세요.
device-nodriver = 드라이버 필요
device-found = 기기 감지: {0}
device-emmc = eMMC {0} · 디스크 ID {1}
device-gpt-invalid = 기기의 파티션 표(GPT)를 읽을 수 없습니다
device-rebooted = 기기를 재부팅했습니다
device-reboot-failed = 재부팅 명령 실패 ({0}). 전원 케이블을 뽑았다 꽂으세요.

# --- Connect ---
connect-title = 기기를 PC 에 연결하세요
connect-wait-log = 기기 연결을 기다립니다 (화면 안내 참고)
connect-waiting = 기다린 시간 {0}
connect-body = 1. 기기의 전원을 뽑습니다 (완전히 꺼야 합니다).\n2. USB 데이터 케이블로 기기와 PC 를 연결합니다.\n3. 기기에 전원을 다시 연결합니다.\n4. 켜지는 동안 기기가 '프리로더 모드' 로 잠깐 잡힙니다. 이 프로그램이 그 순간을 잡아 BootROM 모드로 바꾼 뒤 Download Agent 를 올립니다.\n\n버튼 조합이나 테스트 패드는 필요 없습니다. 아래 상태가 바뀌면 자동으로 다음으로 넘어갑니다.\n잡히지 않으면 전원을 뽑고 USB 를 꽂은 상태에서 다시 전원을 연결하세요. 전원을 넣는 순간이 중요합니다.
connect-trouble = 계속 인식되지 않으면:\n· 충전 전용이 아닌 데이터 케이블인지, 커넥터가 끝까지 들어갔는지 확인합니다.\n· 허브·모니터·전면 포트 말고 PC 본체 뒤쪽 포트에 직접 꽂습니다. USB 2.0 포트가 더 안정적입니다.\n· 전원을 완전히 뽑고(몇 초 기다린 뒤) 처음부터 다시 합니다. USB 를 먼저 꽂고 전원을 나중에 넣습니다.
connect-trouble-linux = · Linux: 장치는 보이는데 열 수 없으면 이 프로그램이 임시 권한 규칙을 제안합니다.
connect-trouble-windows = · Windows: 장치가 '드라이버 필요' 로 보이면 이 프로그램이 WinUSB 드라이버 설치(Zadig)를 안내합니다.

# --- USB ---
usb-permission-ask = USB 장치에 접근할 권한이 없습니다. 실행하는 동안만 임시 규칙({0})을 추가할까요? (sudo 암호 입력, 끝나면 자동으로 지움)
usb-permission-denied = USB 접근 권한이 없어 진행할 수 없습니다
usb-permission-failed = USB 접근 권한을 얻지 못했습니다. 관리자(root)로 다시 실행하거나 MediaTek(0e8d) udev 규칙을 설치하세요
usb-permission-ok = 임시 USB 접근 규칙을 추가했습니다 (프로그램을 끝내면 지웁니다)
usb-sudo-explain = 네이버페이 커넥트(MediaTek 0e8d)에 접근하기 위한 임시 udev 규칙을 /run 에 추가합니다. 영구적인 시스템 변경은 없으며 프로그램 종료 시 지웁니다. sudo 암호를 입력하세요.
usb-disappeared = 장치가 사라졌습니다. 전원을 다시 연결하면 이어서 진행합니다
usb-open-failed = 장치를 열 수 없습니다
usb-no-answer = 기기가 응답하지 않습니다. 전원과 USB 를 뽑고 다시 연결하세요
usb-ready = 기기 준비 완료 (BootROM + Download Agent)
host-udev-removed = 임시 USB 접근 규칙을 지웠습니다.
host-udev-remove-failed = 임시 USB 규칙을 지우지 못했습니다: {0} (재부팅하면 사라집니다)

# --- Windows driver ---
driver-title = WinUSB 드라이버 설치
driver-missing = 기기는 보이지만 WinUSB 드라이버가 없습니다
driver-ask = Zadig(WinUSB 드라이버 설치 도구)를 내려받아 실행할까요? 관리자 권한 창이 뜹니다.
driver-needed = WinUSB 드라이버가 있어야 진행할 수 있습니다
driver-launch-failed = Zadig 를 실행하지 못했습니다 (downloads/ 의 zadig 파일을 직접 실행하세요)
driver-ok = WinUSB 드라이버 확인
driver-body = Zadig 창에서:\n1. 목록에서 'MediaTek USB Port' 또는 'USB Device(VID_0E8D)' 를 고릅니다. 안 보이면 메뉴 Options → List All Devices 를 켭니다.\n2. 오른쪽 드라이버가 WinUSB 인지 확인합니다.\n3. Install Driver (또는 Replace Driver) 를 누르고 끝날 때까지 기다립니다.\n설치되면 자동으로 다음으로 넘어갑니다. 프리로더(2000)와 BootROM(0003)은 각각 한 번씩 필요할 수 있습니다.

# --- Downloads ---
prepare-downloads = 필요한 파일 내려받기 (downloads/)
dl-progress = 받는 중: {0}
dl-verify = 확인 중: {0}
dl-cached = 이미 받음: {0}
dl-done = 받기 완료: {0}
dl-retry = {0} 받기 실패 (시도 {1}): {2} — 다시 시도합니다
dl-failed = 내려받기 실패: {0} (다시 실행하면 이어 받습니다)
dl-hash-mismatch = {0} 의 해시가 다릅니다 (예상 {1}, 실제 {2}). .bad 로 옮겼습니다
dl-hash-redownload = {0} 의 해시가 달라 다시 받습니다

# --- Writing ---
write-part = {0} 쓰기 (시작 {1}, {2})
write-progress = 쓰는 중: {0}
verify-progress = 다시 읽어 확인: {0}
write-ok = {0} 쓰기·확인 완료
write-failed = {0} 쓰기 실패. 재부팅하지 말고 '순정으로 되돌리기' 를 실행하세요
readback-failed = {0} 다시 읽기 실패
readback-mismatch = {0} 를 다시 읽은 내용이 다릅니다. 재부팅하지 말고 '순정으로 되돌리기' 를 실행하세요

# --- Backup ---
backup-dir = 백업 폴더: {0}
backup-reading = {0} 읽기 (시작 {1}, {2})
backup-progress = 백업 중: {0}
backup-skip-done = {0}: 이미 받음, 건너뜀
backup-part-ok = {0} 완료 ({1})
backup-part-failed = {0} 를 백업하지 못했습니다. 전원을 뽑고 다시 연결한 뒤 다시 실행하면 이어서 합니다
backup-skip-userdata = userdata 는 건너뜁니다 (선택)
backup-vendor = 순정 vendor: {0}, 빌드 {1}
backup-vendor-unknown = 순정 vendor 정보를 읽지 못했습니다: {0}
backup-not-stock = 이 백업은 순정 상태가 아닌 것 같습니다 (이미 다른 OS 를 설치한 기기?). 순정 복구에는 쓸 수 있지만 LineageOS 빌드에는 쓸 수 없습니다
backup-incomplete = 백업이 완전하지 않습니다: {0}
backup-complete = 백업 완료: {0}
backup-keep-safe = 이 폴더는 순정으로 돌아가는 유일한 수단입니다. 다른 곳에도 복사해 두고, 다른 사람과 공유하지 마세요.
backup-found = 이 기기의 백업이 있습니다: {0}
backup-resume-ask = 끝나지 않은 백업({0})이 있습니다. 이어서 할까요? ('아니오' 면 새로 백업합니다)
backup-userdata-ask = userdata(개인 데이터, {0}, 오래 걸림)도 백업할까요? 빼도 순정 복구는 됩니다(공장 초기화 상태로).
backup-summary = {0} (순정 빌드 {1}, {2})
backup-with-userdata = userdata 포함
backup-without-userdata = userdata 제외
backup-missing-file = 백업 {1} 에 {0} 가 없습니다
backup-verifying = 백업 확인: {0}
backup-damaged = 백업 {1} 의 {0} 가 SHA256SUMS 와 다릅니다 (손상?)
backup-verified = 백업 확인 완료: {0}

# --- Restore ---
restore-no-backup = 이 기기의 완전한 백업이 없습니다 (다른 기기의 백업은 쓸 수 없습니다)
restore-pick = 어느 백업으로 되돌릴까요?
restore-wrong-device = 기기의 파티션 표가 이 백업과 맞지 않습니다. 다른 기기이거나 다른 백업입니다
restore-set-ask = 무엇을 되돌릴까요?
restore-set-default = 기본 (권장): 파티션 표, super, boot, vbmeta, dtbo, vendor_boot, init_boot, md_udc, misc, metadata (백업에 있는 것만)
restore-set-full = 전체: 백업의 모든 파티션 (seccfg 포함 — 부트로더가 다시 잠깁니다) — 기본 복구 후에도 부팅이 안 될 때만
restore-userdata-ask = 백업한 userdata(개인 데이터)까지 그대로 되돌릴까요? ({0}, 느림. '아니오' 면 공장 초기화 상태)
restore-checking = 백업 확인
restore-plan = 백업 {0} 으로 되돌립니다: {1}
restore-wipe-userdata = userdata 앞부분을 비웁니다 (순정이 첫 부팅 때 포맷 = 공장 초기화)
restore-confirm = 기기의 위 파티션들을 백업 내용으로 덮어씁니다.
restore-done = 순정 복구 완료
restore-first-boot = 초기화 후 첫 부팅은 오래 걸립니다. 순정 설정 화면이 뜨면 끝입니다.

# --- LineageOS build ---
build-check-backup = 순정 백업 확인
build-not-stock = 순정 상태의 백업이 아닙니다. LineageOS 빌드에는 순정 기기에서 만든 백업이 필요합니다
build-no-sepolicy = vendor SELinux 버전을 읽을 수 없습니다
build-vendor = 순정 vendor: {0}, 빌드 {1}, SELinux {2}
build-missing-part = 순정 super 에 {0} 파티션이 없습니다
build-extract = 꺼내는 중: {0}
build-gsi = LineageOS {0} GSI 준비
build-download = 내려받기 (최신 GSI·Magisk)
github-latest = 최신 {0}: {1}
github-offline = 최신 {0} 을(를) 확인하지 못해 받아 둔 {1} 을(를) 씁니다 ({2})
github-latest-failed = 최신 {0} 정보를 GitHub 에서 받지 못했고, 받아 둔 파일도 없습니다. 인터넷 연결을 확인하세요
build-microg = microG Services {0} + Companion {1} (공식 릴리스) 모듈 만들기
build-magisk = boot.img 에 Magisk {0} 넣기 (Zygisk·DenyList·숨기기 자동 설정)
build-magisk-ramdisk = ramdisk {0} → {1}
build-boot-too-big = boot.img({0})가 boot 파티션({1})보다 큽니다
build-decompress = 압축 푸는 중: GSI
build-gsi-not-ext4 = GSI 가 ext4 이미지가 아닙니다
build-gsi-no-mapping = 이 GSI(Android {0})에는 vendor SELinux {1} 매핑이 없어 이 기기에서 부팅할 수 없습니다 (지원: {2})
build-gsi-no-vndk = 이 GSI(Android {0})에는 순정 vendor 용 VNDK {1} 라이브러리(com.android.vndk.v{1}.apex)가 없어 이 기기에서 부팅할 수 없습니다
build-gsi-ok = GSI: Android {0}, 보안 패치 {1}, {2}
build-vendor-fstab = vendor fstab 수정
build-vendor-fstab-ok = vendor fstab 수정 완료 ({0}곳)
build-boot = boot.img: 1단계 fstab 수정
build-boot-ok = boot.img 준비 (커널·dtb 그대로)
build-vbmeta = vbmeta.img: dm-verity 끔, 로컬 키 서명
build-vbmeta-ok = vbmeta.img 준비
build-key-created = 로컬 AVB 서명 키를 만들었습니다: {0}
build-layout = super 배치 계산
build-layout-ok = 필요 {0}, super {1}
build-super-grows = super 를 {0} 로 키웁니다: 파티션 표가 바뀌고 userdata 가 {1} 줄어듭니다 (복구 시 원래대로)
build-super = super.img 만들기
build-super-write = super.img 쓰는 중
build-verify = 결과 확인: {0}
build-super-ok = super.img 확인 완료 (파티션마다 원본과 같음)
build-done = 빌드 완료: {0}
build-modules-zip = Magisk 가 이미 있는 기기용 모듈 zip: {0} (Magisk 앱 → 모듈 → 저장소에서 설치)
build-cached = 이미 만든 빌드를 씁니다: {0}
build-removed-old = 예전 빌드 삭제: {0}

# --- LineageOS install ---
flash-check-build = 설치 파일 확인
flash-verify-file = 확인 중: {0}
flash-build-damaged = 설치 파일 {0} 이 손상됐습니다. 해당 output 폴더를 지우고 다시 실행하세요
flash-plan = 설치: {0} ({1}) · 백업 {2}
flash-gpt-change = 파티션 표를 바꿉니다 (super {0})
los-flash-confirm = 기기의 앱과 데이터가 모두 지워지고 LineageOS {0} 이(가) 설치됩니다. 부트로더는 건드리지 않습니다. 파티션은 백업으로 순정 상태로 되돌릴 수 있지만, RPMB·보안 요소·결제 키는 백업에 없으므로 결제 기능까지 돌아온다는 보장은 없습니다.
los-flash-done = 기록 완료
los-installed = LineageOS {0} 설치 완료
los-first-boot-magisk = Magisk: 부팅이 끝나고 잠시 뒤 Magisk 앱이 자동으로 설치되고, Zygisk·DenyList 가 켜져 있습니다. 루트 권한을 준 앱 말고는 모든 앱에 루팅이 숨겨집니다 (30초마다 새 앱도 확인). 루트가 필요한 앱은 Magisk 앱 → DenyList 설정에서 빼면 루트를 요청할 수 있습니다. Magisk 앱 자체를 숨기려면 Magisk 앱 → 설정 → '앱 숨기기'. 빌드 때 고른 모듈은 첫 부팅부터 적용되고(필요 없으면 Magisk 앱 → 모듈에서 끄거나 지우기; microG 는 microG 설정 → 자체 점검에서 확인, 설정 파일은 /data/adb/npc/), 고른 앱은 Magisk 앱 다음에 자동으로 설치됩니다. Shizuku Next 는 루트 권한이 미리 허락돼 있어, 앱에서 루트로 '시작' 을 한 번 누르면 묻지 않고 시작됩니다(앱 설정에서 부팅 때 자동 시작을 켤 수 있음).
los-variant-ask = 만들 종류를 고르세요
los-variant-magisk = LineageOS {0} + Magisk (최신) — 루팅 + 숨기기 (넣을 모듈·앱은 다음 화면에서 고름)
los-variant-vanilla = LineageOS {0} vanilla — 루트 없음
los-extras-ask = Magisk 판에 함께 넣을 것을 고르세요
los-extra-microg = microG (최신) — 구글 서비스 대체(푸시·위치·계정), GApps 없이
los-extra-shizuku = Shizuku Next (최신, 앱) — 다른 앱에 시스템 권한 API 제공, 루트 권한 미리 허락
los-first-boot = 첫 부팅은 5~10분 걸릴 수 있습니다(/data 포맷). 15분이 지나도 부팅되지 않으면 '부팅 문제 진단' 또는 '순정으로 되돌리기' 를 실행하세요.

# --- Diagnostics ---
diag-reading = 읽는 중: {0}
diag-super-size = super 크기 {0}
diag-super-build = super 에 들어 있는 빌드: {0}
diag-super-stock = super 는 순정입니다 (백업 {0})
diag-super-unknown = super 가 알려진 빌드·백업과 다릅니다
diag-same-build = {0}: 빌드 {1} 와 같음
diag-same-stock = {0}: 순정 백업과 같음
diag-differs = {0}: 빌드·백업 어느 것과도 다름
diag-vbmeta-invalid = vbmeta 가 AVB0 로 시작하지 않습니다 (dm-verity 오류로 무효화됐을 수 있음)
diag-misc = misc(부트로더 메시지): {0}
diag-metadata-ok = metadata 가 포맷됨 → 1단계 마운트까지 부팅함
diag-metadata-bad = metadata 가 포맷되지 않음 → 1단계 마운트 전에 실패했거나 거기까지 못 감
diag-userdata-ok = userdata 가 포맷됨 → /data 마운트까지 부팅함
diag-userdata-bad = userdata 가 포맷되지 않음 → /data 까지 못 감
diag-ext4 = 이름 '{0}', 만든 시각 {1}, 마지막 마운트 {2}, 마운트 횟수 {3}
diag-cache = 순정 recovery 로그 저장: {0}
diag-cache-none = cache 가 ext4 가 아닙니다 (recovery 로그 없음)
diag-hint = 실패 원인은 보통 cache-last_kmsg.txt 에 남습니다. 언제든 '순정으로 되돌리기' 로 복구할 수 있습니다.
diag-reboot-ask = 기기를 재부팅할까요? ('아니오' 면 BootROM(Download Agent) 상태로 둡니다 — 바로 복구·재설치 가능)
diag-saved = 진단 결과: {0}
# --- 기기 연결 (MediaTek) ---
device-fastboot-body = 기기가 fastboot 모드입니다. 이 프로그램은 fastboot 를 쓰지 않습니다. 전원을 뽑았다가 USB 를 꽂은 채로 다시 전원을 넣어 프리로더 모드로 들어가세요.
mtk-to-brom = 프리로더 → BootROM 으로 전환합니다
mtk-to-brom-failed = BootROM 으로 전환하지 못했습니다. 전원을 뽑고 다시 연결하세요
mtk-brom-failed = BootROM 이 응답하지 않습니다. 전원과 USB 를 뽑고 다시 연결하세요
mtk-hwcode = 하드웨어 코드 {0}
mtk-target-config = 보안 설정(target config) {0} (보안 비트 {1})
mtk-pl-usbdesc = USB 구성: {0}
mtk-pl-line-fail = 프리로더 시리얼 라인 설정에 실패했습니다 ({0})
mtk-pl-handshake = 프리로더 핸드셰이크를 시도합니다…
mtk-pl-handshake-ok = 프리로더가 핸드셰이크에 응답했습니다
mtk-pl-handshake-fail = 프리로더가 핸드셰이크에 응답하지 않습니다 ({0})
mtk-pl-hwcode = 프리로더 하드웨어 코드 {0}
mtk-pl-hwcode-fail = 프리로더에서 하드웨어 코드를 읽지 못했습니다 ({0})
mtk-pl-drop = BootROM 복귀 명령(jump_da 0)을 보냅니다
mtk-pl-probe = 프리로더가 무엇을 돌려주는지 살펴봅니다…
mtk-pl-probe-banner = 프리로더가 먼저 보낸 바이트: {0}
mtk-pl-probe-send = 보냄 {0} → 받음 {1}
mtk-pl-probe-none = 보냄 {0} → 응답 없음(타임아웃)
mtk-pl-probe-writefail = 보냄 {0} → 쓰기 실패 ({1})
mtk-loading-da = Download Agent 적재 중: {0} (RAM 에만 올립니다. eMMC 에는 쓰지 않습니다)
mtk-da-stage1 = DA 1단계 전송: {0} → {1}
mtk-da-checksum = DA 1단계 체크섬 {0}
mtk-da-sync = DA 1단계 동기화 바이트 {0}
mtk-da-line-fail = DA 시리얼 라인 설정에 실패했습니다 ({0})
mtk-da-sync-reply = SYNC 뒤 기기 응답: {0}
mtk-da-usb-ids = 지금 USB 에 보이는 MediaTek 장치: {0}
mtk-da-agent = DA 1단계 실행됨 (연결 에이전트: {0})
mtk-emi-found = DRAM 설정(EMI)을 찾았습니다: {0} ({1})
mtk-emi-missing = DRAM 설정(EMI)이 없습니다. 이 기종 순정 펌웨어의 preloader 이미지를 {0} 폴더에 넣어 주세요 (파일명에 preloader 포함 권장)
mtk-brom-bypass = BootROM 메모리 접근 우회를 통해 기기 SRAM 에서 preloader 를 추출합니다…
mtk-brom-bypass-ok = 기기 SRAM 에서 preloader({0}) 와 EMI({1}) 를 추출했습니다
mtk-brom-bypass-fail = BootROM 우회로 preloader 를 추출하지 못했습니다 ({0})
mtk-da-emmc-pre = eMMC: {0}, CID {1}
mtk-da-emi = DRAM 설정(EMI) {0} 를 찾았습니다
mtk-da-dram-ok = DRAM 초기화 완료
mtk-da-stage2 = DA 2단계 전송: {0} → {1}
mtk-da-stage2-ok = DA 2단계 실행됨
mtk-pl-da = 프리로더에서 바로 Download Agent 를 올려 봅니다 (DRAM 이 이미 켜져 있어 EMI 설정이 필요 없습니다)
mtk-pl-da-fail = 프리로더에서 DA 를 올리지 못했습니다. 다음에는 BootROM 경로로 시도합니다: {0}
mtk-replug = 기기를 다시 연결하세요
mtk-replug-body = USB 케이블을 뽑았다가 다시 꽂으세요. 다시 연결되면 BootROM 경로로 이어서 진행합니다.
mtk-da-failed = Download Agent 를 올리지 못했습니다. 전원과 USB 를 뽑고 다시 연결하세요
mtk-no-emmc = eMMC 크기를 읽지 못했습니다. 진행하지 마세요
backup-layout-read = 기기에서 파티션 표를 읽었습니다 ({0}개)
build-no-fstab = vendor 또는 boot 램디스크에서 fstab 파일을 찾지 못했습니다
# --- 부트로더 잠금 해제 ---
step-unlock = 잠금 해제
step-unlock-desc = 부트로더 잠금을 해제합니다. seccfg 파티션의 첫 512바이트(잠금 상태 기록) 한 곳만 고쳐 쓰고, 쓴 뒤 다시 읽어 확인합니다.\n잠금이 풀려 있어야 설치 단계에서 만든 boot·vbmeta 를 기기가 받아들입니다.\n\n되돌릴 수 없습니다. 제조사 보증과 결제 기능에 영향이 있을 수 있고, RPMB·보안 요소·결제 키는 백업에 들어가지 않습니다.\n이 기기의 완전한 백업이 없거나, 백업의 seccfg 가 기기와 다르면 진행하지 않습니다.
unlock-no-seccfg = 기기에 seccfg 파티션이 없습니다. 이 기기가 맞는지 확인하세요
unlock-wrong-size = seccfg 크기가 예상과 다릅니다 ({0}). 진행하지 않습니다
unlock-need-backup = 이 기기의 완전한 백업이 없습니다. 잠금 해제 전에 원래 seccfg 가 PC 에 있어야 합니다. '백업' 단계를 먼저 실행하세요
unlock-backup-differs = 기기의 seccfg 가 백업 {0} 의 seccfg 와 다릅니다. 지금 상태를 다시 백업한 뒤 진행하세요
unlock-already = 부트로더가 이미 잠금 해제 상태입니다
unlock-explain = 잠금 상태 기록 한 섹터(512바이트)만 고쳐 씁니다. 다른 바이트는 그대로 두고, 쓴 뒤 파티션 전체를 다시 읽어 확인합니다.
unlock-irreversible = 되돌리지 못할 수 있습니다. RPMB·보안 요소·결제 키는 백업에 들어가지 않으므로, 나중에 순정으로 복구해도 결제 기능이 영구히 동작하지 않을 수 있습니다.
unlock-confirm = 부트로더 잠금을 해제합니다. 계속하려면 UNLOCK 을 입력하세요
unlock-writing = seccfg 잠금 상태 기록을 씁니다
unlock-verify = seccfg 다시 읽는 중
unlock-readback-failed = 쓴 내용을 다시 읽어 확인하지 못했습니다. 전원을 뽑지 말고 기기 상태를 확인하세요
unlock-done = 부트로더 잠금을 해제했습니다
flash-need-unlock = 부트로더가 잠겨 있습니다. '잠금 해제' 단계를 먼저 실행하세요
# --- LED 컨트롤 앱 ---
los-extra-led = LED 컨트롤 앱
app-led-missing = LED 컨트롤 앱 APK 를 찾지 못했습니다. app/ 을 Flutter 로 빌드하거나 (README 의 LED 컨트롤 도구) downloads/{0} 에 두세요
app-led-found = LED 컨트롤 앱 APK: {0}
diag-no-part = 이 기기에는 {0} 파티션이 없습니다 (건너뜀)

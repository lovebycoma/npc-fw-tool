# TODO

## 현재 진행 상황 (2026-12-18, 실기기 세션 — 네이버페이 커넥트 실물로 테스트 중)

연결 파이프라인을 실기기로 끝까지 밀어보는 중. **DA 1단계까지는 실기기에서 동작**하고, 2단계(본체 적재)가 EMI(DRAM 설정)
때문에 막혀 있음. 아래가 세션에서 확인/구현한 전부.

### 실기기에서 확인된 사실 (추측 아님)
- 전원 연결 몇 초 뒤 프리로더 `0E8D:2000` 로 열거됨. `jump_da(0)` 으로 BootROM `0E8D:0003` 전환됨.
- 프리로더/BROM 모두 CDC-ACM. Linux 에서 cdc_acm 분리 + comm/data 인터페이스 둘 다 claim, 라인코딩(921600 8N1, RTS) 필요.
  ModemManager 가 프리로더를 물면 막히므로 udev 규칙에 `ID_MM_DEVICE_IGNORE` + 재연결 필요.
- BROM: 한 바이트씩 보수 에코 핸드셰이크 통과, GET_HW_CODE=`0x0707`, GET_TARGET_CONFIG=`0x000000e0`(SBC/SLA/DAA 전부 0).
- **BootROM 메모리 명령은 잠겨 있음(target_config 와 별개):** READ32 → `0x1d0a`, WRITE32(워치독) → `0x0001`. 그래서 워치독은
  건드리지 않음(2단계 DA 가 직접 끔). 메모리가 잠겨 SRAM 에서 프리로더를 긁어낼 수 없음.
- DA 파일(`MTK_DA_V5.bin`, `MTK_AllInOne_DA_v3`)은 SoC 코드 `0x6768`(=`pins::DA_CODE`, BROM `0x0707` 과 다름)로 엔트리를
  키잉. 엔트리 23: region[1]=1단계(적재 `0x00200000`, 258072B, sig 0x100), region[2]=2단계(`0x40000000`, 361148B).
- **DA 1단계 bring-up 동작(실기기):** SEND_DA(region[1]→0x200000) → JUMP_DA → 기기가 raw `0xC0` 송신(이게 sync) →
  프레임 `SYNC_SIGNAL`(0x434E5953) 송신하고 응답은 읽지 않음 → SETUP_ENVIRONMENT(cmd 프레임 + 5×u32 param 프레임,
  사이에 상태 없음, 끝에 상태 1개) → SETUP_HW_INIT(cmd + u32 0, 상태 1개) → 기기가 `SYNC_SIGNAL` 되돌려줌(1단계 완료) →
  DEVICE_CTRL/GET_CONNECTION_AGENT(`0x04000A`)=`brom`.
- **1단계에서 GET_EMMC_INFO(`0x040001`) 동작(DRAM 없이도):** user 영역 **29.1 GiB**,
  CID `ab 01 22 51 4b 31 31 58 20 10 37 13 03 72 1d dd`(ASCII `QK11X`). 실기기 첫 판독값.

### 프로토콜 교정 (실기기로 바로잡은 것 — da.rs 주석과 일치)
- XFlash 프레임 헤더(12바이트)는 **한 번의 bulk write** 로 보내야 함. 4바이트씩 쪼개 보내면 DA 가 짧은 패킷에서 수신을
  끝내고 더는 OUT 을 받지 않음(실기기에서 멈춤 확인).
- SETUP_ENVIRONMENT `log_channel=1`(UART). `2`(USB)로 두면 DA 가 로그를 USB IN 으로 쏟아내 아무도 안 읽어 OUT 이 막힘.
  파라미터: `[da_log_level=2, log_channel=1, system_os=1(LINUX), ufs_provision=0, 0]`.
- 상태 OK payload 는 `0xFEEEEEEF`(또는 `0x00000000`). 2바이트 u16 상태(0=OK)도 존재.
- READ_DATA 데이터 루프: 청크마다 호스트가 0 dword 프레임으로 ACK(응답 안 읽음). 4바이트 이하 프레임은 상태.

### EMI 블로커 — 2단계(0x40000000, DRAM)를 못 올림. 기기에서 직접 뽑는 경로 3개 전부 막힘
1. 프리로더에서 DA 적재 → `0x7024` DAA_SIG_VERIFY_FAILED. 프리로더가 범용 MTK DA 서명을 검증·거부. mtkclient 도 우회 없음.
   (프리로더 모드였다면 DRAM 이 이미 올라와 EMI 가 필요 없었을 텐데, 이 서명 검증 때문에 그 해피패스가 닫힘.)
2. BROM READ32(SRAM 0x200000) → `0x1d0a`(메모리 접근 게이트). 그래서 SRAM 의 프리로더를 못 읽음.
3. 1단계 DA READ_DATA(BOOT1) → `0xC0010003`(1단계엔 저장소 읽기 명령 없음; DRAM 올라온 2단계에만 있음).
- EMI 는 **기종 공통(유닛별 아님).** mtkclient 참고: target_config 에 보안 비트가 있으면 kamakiri2 USB 우회로 메모리를 열고
  SRAM 에 남은 프리로더를 READ32 로 덤프해 EMI 자체 추출. 보안 비트가 0 이면(우리 `0xe0`) mtkclient 는 우회를 건너뛰고
  번들/`--preloader` 파일에 의존 → **기본 동작으론 우리 기기를 못 올림**(메모리는 실제로 잠겼는데 target_config 가 오보).

### 지금까지 구현된 것 (빌드/clippy/test 통과)
- `device/mtk/da.rs`: DA 헤더 파싱(`parse_da`), 1단계 bring-up, setup, DEVICE_CTRL(get/set), `send_emi`(INIT_EXT_RAM),
  `boot_to`(2단계), `read_emmc_info`(GET_EMMC_INFO 구조체), READ/WRITE_DATA(파라미터+NandExtension 8×u32, 청크 ACK),
  `extract_emi`(프리로더에서 EMI 추출, GFH 앵커 `4D4D4D 01 38 00 00 00`, 끝의 dramsize 바이트, MTK_BLOADER_INFO 태그 검증).
- `device/mod.rs`: 기본은 BROM 경로. `find_emi` 가 `downloads/` 에서 preloader 이미지를 찾아 `extract_emi`.
  프리로더 직적재는 `NPC_PRELOADER_DA=1` 일 때만 시도(서명 거부 확인 후 기본에서 제외).
- `extract_emi` 단위 테스트 2개 추가.

### 결정 / 다음 작업
- 사용자 선택: **(A) 기기에서 EMI 자동 추출 경로를 구현** (BootROM 공개 우회 → SRAM 의 프리로더 READ32 덤프 → `extract_emi`),
  실패 시 (B) `downloads/` 의 외부 preloader 파일로 폴백. (B) 는 이미 구현됨.
- (A) 구현 시 핵심: target_config `0xe0` 를 믿지 말고 우회를 강제(메모리가 실제로는 잠김). 우회는 mtkclient 가 MT6768(0x707)용으로
  수록한 공개 BootROM 경로. 전제: 프리로더가 SRAM `0x200000` 에 남아 있어야 함(우리는 프리로더를 크래시시켜 BROM 진입하므로 남아 있음).
  MT6768 은 대체로 우회 가능하나 일부 유닛은 패치돼 실패할 수 있음(그 경우 (B) 필수).
- 아직 커밋 안 함. 1단계+EMI 입력 경로까지 동작하는 현 상태를 논리 단위로 커밋할지 사용자 확인 필요.

## 실기기 필요 — 기기 계층 (최우선)

- [x] 연결: 프리로더(0E8D:2000) 감지 → BootROM(0E8D:0003) 전환 확인. BootROM 핸드셰이크·하드웨어 코드 `0x0707`·
      보안 설정(`0x000000e0`: SBC/SLA/DAA 모두 clear = insecure) 실기기 확인됨. 워치독 WRITE32 는 BootROM 에서 거부되어
      건드리지 않음(1단계 DA 가 직접 끔). insecure 라 BootROM 익스플로잇 payload 없이 DA 적재.
- [x] DA 헤더 파싱: `MTK_AllInOne_DA` 에서 SoC 코드 `0x6768`(= `pins::DA_CODE`, BootROM `0x0707` 과 다름) 엔트리의
      region[1](1단계, 적재 `0x00200000`) / region[2](2단계, `0x40000000`) 추출. 실제 파일로 검증됨.
- [x] **1단계 bring-up 실기기 확인됨**: SEND_DA/JUMP_DA → 기기가 raw `0xC0` 송신(이게 sync) → 프레임 `SYNC_SIGNAL`
      송신(응답 안 읽음) → SETUP_ENVIRONMENT(cmd+5×u32 param, 상태 사이에 없음) → SETUP_HW_INIT → 기기가
      `SYNC_SIGNAL` 되돌려줌(1단계 완료) → DEVICE_CTRL/GET_CONNECTION_AGENT=`brom`. 교정 사항:
      XFlash 프레임 헤더는 12바이트를 **한 번에** 써야 함(4바이트씩 쪼개면 멈춤). `log_channel=1`(USB=2 면 멈춤).
      상태 OK payload 는 `0xFEEEEEEF`(0 도 허용). `GET_CONNECTION_AGENT=0x04000A`, `GET_EMMC_INFO=0x040001`.
- [x] **1단계에서 eMMC 정보 읽기 성공**(DRAM 없이도 됨): user 29.1 GiB,
      CID `ab 01 22 51 4b 31 31 58 20 10 37 13 03 72 1d dd` (ASCII `QK11X`). 실기기 첫 판독값.
- [ ] **EMI/DRAM — 2단계 블로커. 막힌 경로 3개(실기기 확인):**
      (1) 프리로더에서 DA 적재 → `0x7024` DAA_SIG_VERIFY_FAILED(프리로더가 범용 MTK DA 서명을 거부, mtkclient 도 우회 없음).
      (2) BootROM READ32(SRAM) → `0x1d0a`, WRITE32(워치독) → `0x0001`. target_config 는 insecure 로 나오지만 BROM
      메모리 읽기/쓰기는 별도로 잠겨 있음 → 기기에서 프리로더를 긁어낼 수 없음.
      (3) 1단계 DA READ_DATA(BOOT1) → `0xC0010003`(1단계엔 저장소 읽기 명령 없음).
      **현재 구현: `downloads/` 에 넣은 이 기종 순정 preloader 이미지에서 EMI 추출(`find_emi`+`extract_emi`).** EMI 는
      기종 공통(유닛별 아님)이라 한 번 구하면 핀 가능. 순정 펌웨어 없이 기기에서 뽑으려면 kamakiri2 USB 오버플로
      익스플로잇(→ boot0 덤프 payload)밖에 없는데, 이 유닛 BROM 이 패치됐으면 불가(도박). 우선순위: 순정 preloader 확보.
- [ ] XFlash 명령/구조체 **UNVERIFIED** 상수 대조(da.rs 인라인 표시): SETUP_ENVIRONMENT 파라미터(특히 LINUX `system_os` 값),
      DEVICE_CTRL 서브커맨드 ID(GET_CONNECTION_AGENT/GET_EMMC_INFO), eMMC 정보 구조체 오프셋(user `0x40`/CID `0x48`),
      READ/WRITE_DATA 파라미터(storage EMMC `0x1`, parttype USER `0x8`/Boot1 `0x1`/Boot2 `0x2`, NandExtension u32 개수).
      첫 실행에서 틀리면 CID·eMMC 크기가 틀리고 쓰기 경계 검사도 틀림.
- [ ] 상태 프레임: XFlash 는 4바이트 u32 상태(0=성공, `0xFEEEEEEF` 는 매직일 뿐). `recv_u32` 가정 확인.
- [ ] `pins::DA_EXT` 는 아직 쓰이지 않음. 순정 DA 가 seccfg 쓰기를 거부하면 언락 단계에서 적재해야 함.
- [ ] 백업: USER 영역 전체 + boot1/boot2, 재개(resume), 해시.
- [ ] GPT·super 크기·파티션 이름(A/B 접미사 `_a` 여부)을 실제로 읽어 AGENTS.md 에 기록.
- [ ] 순정 Android 버전, 커널 버전, vendor SELinux/VNDK 레벨 기록 → Android 17 가능 여부 판단.
- [ ] seccfg 잠금 해제: V4 레코드 필드 위치와 해시 계산이 맞는지(쓰기 전 파싱이 통과해야 함), 해제 후 기기가 실제로 unlocked 인지.
      MT6768 의 V4 해시는 하드웨어 암호화(SEJ)를 거칠 수 있음 — 그 경우 지금 코드는 해시 불일치로 **쓰기 전에** 거부함(안전).
      critical_lock_state 를 0 으로 두는 것이 맞는지도 확인.
- [ ] 설치: super·boot·vbmeta 쓰기와 읽기 검증, 첫 부팅.
- [ ] 되돌리기(restore): 선행 연구에서 한 번도 검증된 적이 없음. **결제 기능 복구는 기대하지 말 것.**

## 실기기 필요 — 빌드

- [ ] vendor/boot 램디스크의 fstab 파일 이름 확인(`fstab.mt6768` 추정) 및 패치 규칙이 이 기기에 맞는지.
- [ ] super 재구성: 논리 파티션 이름(`system_a` 등)과 그룹 이름을 순정 메타데이터에서 가져오는 부분.
- [ ] boot.img 헤더 버전 확인. 현재 구현은 v0–v2 만 지원 → v3/v4(+vendor_boot) 이면 `format/bootimg.rs` 확장 필요.
- [ ] Android 17 GSI 가 순정 vendor 의 SELinux 매핑·VNDK apex 를 포함하는지(빌드 단계가 자동 검사).
- [ ] 순정 커널 버전 확인 및 빌드 단계에서 너무 오래된 커널 거부(최근 Android 는 오래된 커널에서 부팅 반복 가능).
- [ ] 램디스크 lz4-legacy, ext4 `shared_blocks`, super 가 끝에서 두 번째가 아닌 레이아웃 — 실제 기기에서 걸리면 지원 추가.
- [ ] GPT/liblp/boot.img 왕복 테스트(가능하면 lpmake·mkbootimg 결과물과 바이트 비교).

- [ ] Linux: cdc_acm 분리(`detach_and_claim_interface`), 임시 udev 규칙(권한·ModemManager 무시), sudo 입력 중 프리로더가 사라졌을 때 다시 기다리기 — 실제 기기에서 확인.

## LED 컨트롤 도구 (app/)

- [ ] 실제 기기에서 앱 실행 확인 (로컬 `flutter build apk` 는 2026-12-18 통과, CI 빌드는 아직).
- [ ] 9개 LED 채널(`red|green|blue` + `_ic`, `_msr`) 쓰기 확인, 채널별 `max_brightness` 값 기록.
- [ ] Tasker 연동: 브로드캐스트 인텐트 처리.
- [ ] 웹훅(옵션): 앱 내 로컬 HTTP 서버.
- [ ] 부팅 시 BootReceiver 로 웹훅·마지막 색 복원 확인.

## 문서·배포

- [ ] README: 스크린샷.
- [ ] 첫 CI 실행(`main`): musl 정적 Linux 빌드와 Windows 빌드 확인.
- [ ] Windows 실제 실행 및 Zadig 드라이버 흐름(프리로더/BootROM 각각) 확인.

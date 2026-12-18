# TODO

## 현재 진행 상황 (2026-12-18, 실기기 세션 — 네이버페이 커넥트 실물로 테스트 중)

연결 → SRAM EMI 자동 추출(kamakiri2) → 2단계 DA → 전체 백업(29.1 GiB) → 부트로더 잠금 해제(SEJ 하드웨어) →
LineageOS 24.0 (Android 17) + Magisk 31.1 빌드 → 설치(플래싱) → **1·2번째 부팅 및 LED 앱 동작까지 실기기에서 확인 완료**.

### 실기기에서 확인된 사실 (추측 아님)
- 전원 연결 몇 초 뒤 프리로더 `0E8D:2000` 로 열거됨. `jump_da(0)` 으로 BootROM `0E8D:0003` 전환됨.
- 프리로더/BROM 모두 CDC-ACM. Linux 에서 cdc_acm 분리 + comm/data 인터페이스 둘 다 claim, 라인코딩(921600 8N1, RTS) 필요.
  ModemManager 가 프리로더를 물면 막히므로 udev 규칙에 `ID_MM_DEVICE_IGNORE` + 재연결 필요.
- BROM: 한 바이트씩 보수 에코 핸드셰이크 통과, GET_HW_CODE=`0x0707`, GET_TARGET_CONFIG=`0x000000e0`(SBC/SLA/DAA 전부 0).
- **BootROM 메모리 명령은 기본적으로 잠겨 있음(target_config 와 별개):** READ32 → `0x1d0a`, WRITE32(워치독) → `0x0001`.
  `brom::bypass`(kamakiri2 + `mt6768_payload.bin` @ `0x100A00`)로 잠금이 풀리며, `0x0020_0000`~`+256 KiB` SRAM 스캔으로
  프리로더([preloader-sram.bin](downloads/preloader-sram.bin))와 EMI(1.4 KiB) 자동 추출 성공.
- DA 파일(`MTK_DA_V5.bin`)은 SoC 코드 `0x6768`(=`pins::DA_CODE`, BROM `0x0707` 과 다름)로 엔트리 키잉.
  region[1]=1단계(`0x00200000`), region[2]=2단계(`0x40000000`, `boot_to` 시 끝의 `sig_len` `0x100` 제외 필수).
  `patch_da`로 1·2단계 보안/해시 검증 패치 및 1단계 내 2단계 SHA-256 갱신 시 `da_x.bin`(`0x4FFF0000`) 적재·실행 통과.
- **eMMC 및 파티션 레이아웃(실기기 첫 판독값):**
  - user 영역 **29.1 GiB**, boot1/boot2 각 **4.0 MiB**, CID `ab 01 22 51 4b 31 31 58 20 10 37 13 03 72 1d dd`(ASCII `QK11X`).
  - A/B 파티션(`_a`/`_b` 접미사), `disk_guid` = `00000000-0000-0000-0000-000000000000`.
  - `super` **9.0 GiB**, 그 뒤에 `xapex`(300 MiB)·`logo_ext`(24 MiB)가 있고 마지막에 `userdata`(18.6 GiB)가 위치함 (`super`와 `userdata`가 비인접).
  - `super` 내부 논리 파티션(`vendor_a` 등)은 **EROFS (`Z_EROFS` LZ4_0PADDING)**, `odm` 대신 `odm_dlkm_a`·`vendor_dlkm_a`·`system_dlkm_a` 사용.
  - 부트 이미지: **GKI 2.0 (v4)** — `boot_a`(커널만), `init_boot_a`(v4, `lz4-legacy` 램디스크), `vendor_boot_a`(VNDRBOOT v4, `lz4-legacy`, `first_stage_ramdisk/fstab.mt6768`).
- **순정 펌웨어 정보(`vendor_a`):** Android **15** (SDK 35, 빌드 `1778387465`), `ro.product.vendor.device=Npay_connect`, `plat_sepolicy_vers` = **`202404`** (Android 17 GSI 매핑 통과).
- **`seccfg` 잠금 해제(실기기 확인):** 매직 `0x4D4D4D4D`("MMMM"), V4, 크기 60B, 트레일러 해시는 **SEJ(HACC) 하드웨어 암호화**.
  `da_x.bin` 경유 SEJ 레지스터(`0x1000A000`)로 복호화·서명 후 1섹터 쓰기 및 전체 8 MiB 검증 통과.

### 프로토콜 교정 (실기기로 바로잡은 것 — da.rs 주석과 일치)
- XFlash 프레임 헤더(12바이트)는 **한 번의 bulk write** 로 보내야 함. 4바이트씩 쪼개 보내면 DA 가 짧은 패킷에서 수신을
  끝내고 더는 OUT 을 받지 않음(실기기에서 멈춤 확인).
- SETUP_ENVIRONMENT `log_channel=1`(UART). `2`(USB)로 두면 DA 가 로그를 USB IN 으로 쏟아내 아무도 안 읽어 OUT 이 막힘.
  파라미터: `[da_log_level=2, log_channel=1, system_os=1(LINUX), ufs_provision=0, 0]`.
- 상태 OK payload 는 `0xFEEEEEEF`(또는 `0x00000000`). 2바이트 u16 상태(0=OK)도 존재.
- READ_DATA 데이터 루프: 청크마다 호스트가 0 dword 프레임으로 ACK(응답 안 읽음). 4바이트 이하 프레임은 상태.
- WRITE_DATA 데이터 루프: 청크마다 `DT_PROTOCOL_FLOW` 3프레임(`0u32`, `sum & 0xFFFF`, `chunk`) 전송 후 상태 1회 읽기.

## 실기기 확인 — 기기 계층

- [x] 연결: 프리로더(0E8D:2000) → BootROM(0E8D:0003) 전환, 핸드셰이크·`0x0707`·`0x000000e0` 확인.
- [x] DA 헤더 파싱 및 1·2단계 보안 패치(`patch_da`), `da_x.bin` (`0x4FFF0000`) 적재 및 레지스터 R/W 확인.
- [x] **EMI/DRAM + 2단계 DA 부팅 확인**: `brom::bypass`(kamakiri2) → SRAM 프리로더 추출 → `DRAM 초기화 완료` → 2단계 DA 실행.
- [x] **eMMC 정보·GPT·전체 백업 확인**: user 29.1 GiB + boot1/boot2 4 MiB씩 백업 성공(`backup/20261218-205005`, ~17.8 MiB/s).
- [x] **`seccfg` 잠금 해제 쓰기/읽기 검증 통과**: `da_x.bin` + SEJ 하드웨어 해시로 1섹터 쓰기 및 8 MiB 전체 비교 통과 (실기기 unlocked 부팅 확인됨).
- [x] Linux: `cdc_acm` 분리 및 임시 udev 규칙 동작 확인.
- [x] 설치: `super`·`init_boot`·`vendor_boot`·`vbmeta`·`metadata`·`userdata` 쓰기/읽기 검증 및 **1·2번째 부팅 통과**.

## 실기기 확인 — 빌드

- [x] `vendor` EROFS (`Z_EROFS` LZ4_0PADDING) 읽기 및 `fstab.mt6768` 제자리 패치 확인.
- [x] `fstab.mt6768` 확인 및 패치 규칙(`system`/`vendor`/`odm_dlkm`/`vendor_dlkm`, `/data` 암호화 제거) 확인.
- [x] `bootimg` v4 / `vendor_boot` v4 + `lz4-legacy` 램디스크 패치·재패킹 확인.
- [x] 순정 Android 15 (`202404` sepolicy) ↔ LineageOS 24.0 (Android 17) GSI 매핑 검사 및 빌드 완료 (`3.4 GiB` / `super` `9.0 GiB`).
- [x] 실기기 부팅 확인: Android 17 + Magisk + LED 앱 동작 및 1·2번째 재부팅 통과 (`metadata` 순정 f2fs 복원).
- [ ] GPT/liblp/boot.img 왕복 테스트(가능하면 lpmake·mkbootimg 결과물과 바이트 비교).

## LED 컨트롤 도구 (app/)

- [x] 실제 기기에서 앱 실행 및 LED 동작 확인 (로컬 `flutter build apk` 통과, CI 빌드는 아직).
- [x] 9개 LED 채널(`red|green|blue` + `_ic`, `_msr`) 쓰기 확인 (채널별 `max_brightness` 값은 추후 기록).
- [ ] Tasker 연동: 브로드캐스트 인텐트 처리.
- [ ] 웹훅(옵션): 앱 내 로컬 HTTP 서버.
- [ ] 부팅 시 BootReceiver 로 웹훅·마지막 색 복원 확인.

## 문서·배포

- [ ] README: 스크린샷.
- [ ] 첫 CI 실행(`main`): musl 정적 Linux 빌드와 Windows 빌드 확인.
- [ ] Windows 실제 실행 및 Zadig 드라이버 흐름(프리로더/BootROM 각각) 확인.

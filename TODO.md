# TODO

실기기(네이버페이 커넥트)가 아직 없습니다. 아래 "실기기 필요" 항목은 **전부 미검증**입니다.

## 실기기 필요 — 기기 계층 (최우선)

- [ ] 연결: 프리로더(0E8D:2000) 감지 → BootROM(0E8D:0003) 전환. `preloader::drop_to_brom` 이 실제로 통하는지.
- [ ] BootROM: 한 바이트씩 보내는 보수 에코 핸드셰이크, 하드웨어 코드 `0x0707` 확인, 워치독 레지스터 해제.
- [ ] DA: payload → DA 적재(주소 `0x20000000` / `0x40000000` 가정), XFlash 프레이밍(MAGIC/데이터 타입/길이)과
      명령 번호, eMMC 정보 응답의 필드 순서(CID·USER·boot1·boot2). **전부 추정값이며 첫 실행에서 확인해야 합니다.**
- [ ] 읽기 완료 검증: 짧은·긴 읽기, 상태 프레임 4바이트 고정 가정이 실제 DA 와 맞는지(`Da::read`, `recv_u32`).
- [ ] XFlash 명령 번호·인자 형식·영역 코드(Boot1 `0x10`/Boot2 `0x18`)·eMMC 정보 구조체를 공개 구현(mtkclient 등)과 대조.
      2단계 DA 적재를 BROM SEND_DA 로 두 번 보내는 현재 방식이 맞는지. 지금 값이 틀리면 CID·eMMC 크기가 틀리고 쓰기 경계 검사도 틀림.
- [ ] BROM SEND_DA 체크섬(16비트 LE 워드 XOR, BE 로 응답) 가정 확인.
- [ ] 워치독: `pins::WDT_EXPECTED`(키 포함 값)로 쓰는지, 현재 `cur & !1` 읽기-수정-쓰기가 통하는지.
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

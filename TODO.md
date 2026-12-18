# TODO

실기기(네이버페이 커넥트)가 아직 없습니다. 아래 "실기기 필요" 항목은 **전부 미검증**입니다.

## 실기기 필요 — 기기 계층 (최우선)

- [ ] 연결: 프리로더(0E8D:2000) 감지 → BootROM(0E8D:0003) 전환. `preloader::drop_to_brom` 이 실제로 통하는지.
- [ ] BootROM: 한 바이트씩 보내는 보수 에코 핸드셰이크, 하드웨어 코드 `0x0707` 확인, 워치독 레지스터 해제.
- [ ] DA: payload → DA 적재(주소 `0x20000000` / `0x40000000` 가정), XFlash 프레이밍(MAGIC/데이터 타입/길이)과
      명령 번호, eMMC 정보 응답의 필드 순서(CID·USER·boot1·boot2). **전부 추정값이며 첫 실행에서 확인해야 합니다.**
- [ ] 읽기 완료 검증: 짧은 읽기를 성공으로 보지 않는지 (SPEC §8 의 상류 버그).
- [ ] 백업: USER 영역 전체 + boot1/boot2, 재개(resume), 해시.
- [ ] GPT·super 크기·파티션 이름(A/B 접미사 `_a` 여부)을 실제로 읽어 SPEC.md 에 기록.
- [ ] 순정 Android 버전, 커널 버전, vendor SELinux/VNDK 레벨 기록 → Android 17 가능 여부 판단.
- [ ] seccfg 잠금 해제: V4 레코드 필드 위치와 해시 계산이 맞는지(쓰기 전 파싱이 통과해야 함), 해제 후 기기가 실제로 unlocked 인지.
- [ ] 설치: super·boot·vbmeta 쓰기와 읽기 검증, 첫 부팅.
- [ ] 되돌리기(restore): 선행 연구에서 한 번도 검증된 적이 없음. **결제 기능 복구는 기대하지 말 것.**

## 실기기 필요 — 빌드

- [ ] vendor/boot 램디스크의 fstab 파일 이름 확인(`fstab.mt6768` 추정) 및 패치 규칙이 이 기기에 맞는지.
- [ ] super 재구성: 논리 파티션 이름(`system_a` 등)과 그룹 이름을 순정 메타데이터에서 가져오는 부분.
- [ ] boot.img 헤더 버전 확인. 현재 구현은 v0–v2 만 지원 → v3/v4(+vendor_boot) 이면 `format/bootimg.rs` 확장 필요.
- [ ] Android 17 GSI 가 순정 vendor 의 SELinux 매핑·VNDK apex 를 포함하는지(빌드 단계가 자동 검사).

## LED 컨트롤 도구 (app/)

- [ ] Kotlin 앱 + Magisk 모듈 `npc-led` 작성.
- [ ] 9개 LED 채널(`red|green|blue` + `_ic`, `_msr`) 쓰기 확인, 채널별 `max_brightness` 값 기록.
- [ ] Tasker 연동: 브로드캐스트 인텐트 처리.
- [ ] 웹훅(옵션): 앱 내 로컬 HTTP 서버.
- [ ] 부팅 시 자동 시작(Magisk 모듈) 확인.

## 문서·배포

- [ ] README: 스크린샷.
- [ ] 첫 CI 실행(`main`): musl 정적 Linux 빌드와 Windows 빌드 확인.
- [ ] Windows 실제 실행 및 Zadig 드라이버 흐름(프리로더/BootROM 각각) 확인.

> [!CAUTION]
> **면책 조항:** 이 프로젝트는 개인이 만든 비공식 도구이며, 네이버페이(네이버파이낸셜)·제조사와 관계가 없습니다. 어떠한 보증도 하지 않으며, 이 도구를 써서 생기는 데이터 손실, 부팅 실패, 기기 손상, 보증·계약상 불이익의 책임은 모두 사용자에게 있습니다.
>
> **결제 단말입니다.** RPMB·보안 요소·결제 키는 백업에 들어가지 않습니다. 한 번 설치하면 결제 기능을 되살리지 못할 수 있고, 순정으로 되돌리기는 아직 아무도 검증한 적이 없습니다. 쓰지 않는 여유 기기에만 쓰세요.
>
> **아직 실기기에서 한 번도 실행한 적이 없습니다.** 지금은 개발 중인 코드입니다.

<div align="center">

# 네이버페이 커넥트 펌웨어 도구

네이버페이 커넥트에 LineageOS 24(Android 17)를 올리는 실행 파일 하나.

</div>

&nbsp;

| | |
| --- | --- |
| 대상 기기 | 네이버페이 커넥트 (`Npay_connect`, MediaTek MT6768/MT6769) |
| 설치되는 OS | LineageOS 24.0 (Android 17) GSI — Magisk 판 또는 vanilla 판. GApps 없음 |
| PC | Linux 또는 Windows (x86-64), 여유 공간 약 40 GB |
| 필요한 것 | USB 데이터 케이블, 기기 전원 |

mtkclient, fastboot, adb, Python 같은 다른 도구는 필요 없습니다. 필요한 파일은 프로그램이 `downloads/`에 받고 SHA-256으로 확인합니다.

## 단계

| 단계 | 동작 | 기기 |
| --- | --- | --- |
| 1. 준비 | Download Agent 와 payload 를 받습니다. | 불필요 |
| 2. 기기 연결 | 프리로더 → BootROM 으로 바꾸고 DA 를 RAM 에 올립니다. eMMC 에는 쓰지 않습니다. | 필요 |
| 3. 백업 | eMMC 전체(USER + boot1·boot2)를 `backup/<시각>/`에 저장합니다. | 필요 |
| 4. 잠금 해제 | seccfg 의 잠금 상태 기록 한 섹터만 고쳐 씁니다. 되돌릴 수 없습니다. | 필요 |
| 5. 빌드 | 종류(Magisk / vanilla)를 고르고, GSI·Magisk 를 받아 백업의 순정 vendor 와 합쳐 `output/`에 만듭니다. | 불필요 |
| 6. 설치 | `FLASH`를 입력하면 기기에 쓰고, 다시 읽어 확인한 뒤 재부팅합니다. | 필요 |

### 기기 연결

버튼 조합이나 테스트 패드는 필요 없습니다.

1. 기기 전원을 완전히 뽑습니다.
2. USB 데이터 케이블로 기기와 PC 를 연결합니다.
3. 전원을 다시 연결합니다. 켜지는 동안 잠깐 잡히는 프리로더를 프로그램이 잡아 BootROM 으로 바꿉니다.

- Linux: USB 권한이 없으면 실행하는 동안만 쓰는 udev 규칙을 추가합니다(sudo, 종료 시 삭제).
- Windows: 처음 한 번 WinUSB 드라이버가 필요합니다. 프로그램이 Zadig 를 받아 실행하고 방법을 안내합니다.

## LED 컨트롤 도구

카드 리더기 주변의 표시등(앞면·IC 카드 투입구·마그네틱 리더, 각 빨강·초록·파랑)을 켜고 끄는 앱입니다. 소스는 [app/](app/)에 있습니다.

Magisk 판으로 설치하면 빌드할 때 'LED 컨트롤 앱'을 고를 수 있고, 첫 부팅 때 루트 권한이 미리 허락된 상태로 설치됩니다. (vanilla 판에서는 LED sysfs 에 쓸 권한이 없어 동작하지 않습니다.)

APK 만들기 (Android SDK 필요):

```sh
cd app && ./gradlew assembleRelease
cp build/outputs/apk/release/app-release.apk ../downloads/npc-led.apk
```

`downloads/npc-led.apk` 또는 `app/build/outputs/apk/…`에 APK 가 있으면 빌드 단계의 선택 목록에 나타납니다.

**Tasker 등 자동화 앱에서**

| | |
| --- | --- |
| Action | `kr.npcfw.led.SET` (끄기는 `kr.npcfw.led.OFF`) |
| Extras | `zone`: front / ic / msr / all · `color`: 이름(red, green, blue, yellow, cyan, magenta, white, off) 또는 `#rrggbb` · `r`,`g`,`b`: 0–255 · `brightness`: 0–255 · `duration`: 밀리초 뒤 자동으로 꺼짐 |
| 권한 | 보내는 쪽이 `kr.npcfw.led.permission.CONTROL` 을 가져야 합니다 |

**웹훅 (선택, 기본 꺼짐)**

앱에서 포트와 토큰을 정하고 켜면 같은 네트워크에서 HTTP 로 바꿀 수 있습니다.

```
http://<기기 주소>:8787/led?zone=ic&color=red&duration=500&token=<토큰>
http://<기기 주소>:8787/off?zone=all&token=<토큰>
http://<기기 주소>:8787/status?token=<토큰>
```

토큰 없이는 켜지지 않습니다. `Authorization: Bearer <토큰>` 헤더도 됩니다.

## 안전장치

| 안전장치 | 내용 |
| --- | --- |
| 부트로더 | 프리로더는 쓰지 않습니다. 읽기·쓰기는 RAM 에 올린 Download Agent 로만 합니다. |
| 기록 검증 | 쓴 내용은 모두 다시 읽어 SHA-256 으로 비교합니다. 기록 중에는 중단하지 않습니다. |
| 잠금 해제 | seccfg 는 미리 만든 **한 섹터 하나만** 쓸 수 있고, 잠금 상태 외의 바이트가 바뀌면 쓰기 전에 거부합니다. |
| 확인 문구 | 잠금 해제는 `UNLOCK`, 설치는 `FLASH`, 복구는 `RESTORE` 를 입력해야 씁니다. |
| 백업 대조 | GPT 디스크 GUID·배치와 eMMC CID 가 다른 기기의 백업은 거부합니다. |
| PC | 시스템 설정을 영구적으로 바꾸지 않습니다. |

## 개발

```sh
cargo build --release
cargo test --release
```

Rust 1.93 이상. 구조와 기기 관련 사실은 [AGENTS.md](AGENTS.md), 기기에서 확인된 사실은 [docs/cleanroom/SPEC.md](docs/cleanroom/SPEC.md), 남은 작업은 [TODO.md](TODO.md).
화면 문구는 [src/i18n/ko.ftl](src/i18n/ko.ftl)에 있으며, 같은 폴더에 `<언어 코드>.ftl`로 복사해 번역하면 다른 언어를 추가할 수 있습니다.

## 라이선스와 출처

코드는 [MIT](LICENSE). 내려받는 파일은 각자의 라이선스를 따릅니다. 참고 자료와 출처는 [NOTICE.md](NOTICE.md).

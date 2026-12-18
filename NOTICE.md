# 참고 자료와 출처

이 프로그램의 코드는 MIT 라이선스입니다. 아래는 기기 정보의 출처와, 실행할 때 내려받는 외부 파일들입니다.

## 기기 정보의 출처

- **pigeon-brain/naver-connect-tool**, **pigeon-brain/naver-connect-diagnostics** (GPL-3.0) — 이 기기를 처음 열어 본 선행 연구입니다.
  이 저장소는 MIT 라이선스를 유지해야 하므로 **저 프로젝트의 코드를 보거나 가져오지 않았습니다.** 대신 별도의 조사 담당이 공개된 저장소를 읽고
  사실(기기 식별자, USB ID, 프로토콜 절차, sysfs 경로, 통신 프레임 형식 등)만 정리해 [docs/cleanroom/SPEC.md](docs/cleanroom/SPEC.md) 에 적었고,
  구현은 그 사실 정리와 공개된 MediaTek BootROM/DA 프로토콜, Linux LED 클래스 규격을 보고 새로 작성했습니다.
  https://github.com/pigeon-brain/naver-connect-tool
- **MediaTek BootROM / Download Agent 프로토콜** — 공개적으로 알려진 MT67xx 다운로드 프로토콜(핸드셰이크, 레지스터 접근, DA 적재)을 직접 구현했습니다.
- **Android liblp / avbtool / mkbootimg** (AOSP, Apache-2.0) — super 메타데이터, vbmeta, boot.img 형식. 같은 형식을 Rust 로 새로 구현했습니다.
- **tf-fw-tool** (MIT, 같은 작성자) — 화면 구성, 다운로드·해시·경로 처리, GPT/liblp/ext4/boot.img/AVB 구현을 그대로 가져왔습니다.

## 내려받는 파일 (downloads/, 각자의 라이선스)

- **MediaTek Download Agent** `MTK_DA_V5.bin`, MT6768 payload `mt6768_payload.bin`, DA 확장 `da_x.bin` — MediaTek 및 제3자 바이너리로,
  mtkclient(B. Kerler, GPL-3.0) 저장소에서 배포하는 파일을 고정된 SHA-256 으로 받아 **RAM 에만** 올립니다. eMMC 에는 쓰지 않습니다.
  https://github.com/bkerler/mtkclient
- **LineageOS 24.0 (Android 17) GSI** (ext4, arm64) — Aizner 배포본. https://github.com/eyzner/LineageOS-GSI
- **Magisk** (topjohnwu, GPL-3.0) — 빌드할 때 GitHub 최신 정식 릴리스 APK 를 받아, 그 안의 실행 파일로 boot.img 와 npc_magisk 파티션을 만듭니다.
  https://github.com/topjohnwu/Magisk
- **microG Services·Companion** (microG, Apache-2.0) — Magisk 판에서 고르면 최신 릴리스의 공식 APK 를 받아 모듈로 넣습니다.
  https://github.com/microg/GmsCore
- **Shizuku Next** (rushiranpise, Apache-2.0) — Magisk 판에서 고르면 최신 릴리스 APK 를 받아 첫 부팅 때 설치합니다.
  https://github.com/rushiranpise/Shizuku-Next
- **Zadig 2.9** (Windows WinUSB 드라이버 설치) — libwdi, GPL-3.0. https://zadig.akeo.ie

## Rust 라이브러리

nusb, crossterm, rsa, sha1/sha2, flate2, ureq, chrono, serde_json, sevenz-rust2, lzma-rust2, unicode-width, anyhow —
각 crate 의 라이선스(대부분 MIT/Apache-2.0)를 따릅니다.

순정 이미지는 저장소에 포함하지 않습니다. 사용자의 기기 백업에서만 꺼내 씁니다.

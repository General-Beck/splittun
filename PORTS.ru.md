# SplitTun: сборка обеих редакций для трёх архитектур

Сначала прочитайте [инструкцию по установке](ports/INSTALL.ru.md) и [историю изменений](CHANGELOG.ru.md). Для amd64 на Ubuntu 26.04 используется `bash build-deb.sh dist`. Для ARM64 и RISC-V применяются отдельные скрипты ports/. Версия всех пакетов берётся из debian/changelog.

## Сборка

Сценарии рассчитаны на Linux x86_64 с GNU-утилитами, Bash, Cargo, rustc, rust-lld, clang, llvm-ar, openssl, curl, gpgv, ubuntu-keyring, dpkg-dev, apt, xz-utils, jq, desktop-file-utils, binutils, util-linux и qemu-user. В проверенной сборке использованы Ubuntu 26.04, Rust 1.101.0 и QEMU 10.2.1. Cargo.lock обязателен. Работайте без sudo, в пути без пробелов. При сборке из чистого снимка нужны сеть и достаточное место для двух каталогов Cargo.

```bash
rustup target add aarch64-unknown-linux-gnu riscv64gc-unknown-linux-gnu
bash build-deb.sh dist cli
bash build-deb.sh dist desktop
bash ports/all.sh dist
```

Вместо установки целей в rustup можно поместить проверенные компоненты rust-std той же версии в `$PORTS_BUILD/lib/rustlib/<target>/lib`. Этим способом выпущены приложенные пакеты. Переменная PORTS_BUILD должна быть абсолютным путём, по умолчанию используется target/ports. Для заранее заполненного кэша Cargo доступен CARGO_NET_OFFLINE=true. Загрузка подписанных индексов и пакетов Ubuntu отделена от Cargo.

| Параметр | ARM64 | RISC-V |
|---|---|---|
| Серия, компонент | resolute/main | noble/main |
| Target | aarch64-unknown-linux-gnu | riscv64gc-unknown-linux-gnu |
| Загрузчик в /lib | ld-linux-aarch64.so.1 | ld-linux-riscv64-lp64d.so.1 |
| glibc среды линковки | 2.43 | 2.39 |
| Максимальная требуемая версия символов GLIBC | 2.39 | 2.39 |
| Эмулируемое ядро Ubuntu | 7.0.0-14-generic | 6.8.0-31-generic |

Сценарий prepare.sh проверяет подпись InRelease системным архивным ключом Ubuntu, SHA-256 индекса Packages.xz и каждого файла .deb. Используются базовые индексы релиза, не updates. APT читает проверенную копию индекса локально с отдельными каталогами и пустой базой dpkg. Режим trusted=yes относится только к этой подготовленной локальной копии, не к внешнему репозиторию или настройкам хоста. Библиотеки sysroot не включены в DEB, на целевой машине их предоставляет её пакетный менеджер.

build.sh вызывает rust-lld с целевыми объектами запуска и библиотеками. package.sh формирует отдельный control, проверяет архитектуру, загрузчик, версии GLIBC, список динамических зависимостей и запуск через QEMU. Проверяются также контрольные суммы файлов после распаковки и точное совпадение бинарника. При обновлении зависимостей пересмотрите пороги libc6 и libgcc-s1. Не используйте вывод host ldd или dpkg-shlibdeps amd64 для подтверждения ABI другого процессора.

## Проверки по отдельности

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
bash tests/demo.sh target/debug/splittun
bash ports/profiles.sh target/debug/splittun
bash ports/status-limit.sh target/debug/splittun
npm install --prefix target/ui --no-save --ignore-scripts jsdom@26.1.0
NODE_PATH="$PWD/target/ui/node_modules" node ports/profile.cjs
```

Для одной цели: задайте a=arm64 либо a=riscv64. QEMU user-mode запускает машинный код приложения с целевой libc, но ядро и внешние утилиты для demo предоставляет хост. Профили тестируются только с временными сокетами и состоянием. Для VM дополнительно нужны qemu-system-aarch64, qemu-system-riscv64, OpenSBI, kmod, cpio, gzip и zstd. Если QEMU не находит прошивку RISC-V, укажите абсолютный путь к generic/fw_dynamic.bin в OPENSBI.

```bash
a=riscv64
bash ports/prepare.sh "$a"
bash ports/build.sh "$a" dist desktop  # или cli для серверной сборки
pkg="dist/splittun_$(dpkg-parsechangelog -SVersion)_${a}.deb"
bash ports/prepare.sh "$a" "$pkg"
bash ports/demo.sh "$pkg"
bash ports/prepare.sh "$a" vm
bash ports/vm.sh "$a" "$pkg"  # третий аргумент: старый DEB для тестирования обновления
```

Для обеих архитектур с VM выполните `VM=1 bash ports/all.sh dist`. Гостевая система использует временный initramfs, без внешнего NIC, образов системных дисков и каталогов хоста. Не запускайте guest.sh, drift.sh, tests/deb-guest.sh и tests/kernel-vm.sh вручную. Файл drift.sh встраивается внутрь гостевого теста. Гостевой тест проверяет потерю выбранных ip rule, имитирует ошибки удаления правил в двух точках и возобновляет очистку через refresh или перезапуск. Все проверки P1 обязательны и завершают тест с ошибкой при регрессии.

Для проверки обновления и отката передайте в `ports/vm.sh`, `tests/deb-vm.sh` и `tests/qemu-ubuntu.sh` третьим аргументом проверенный предыдущий DEB той же редакции и архитектуры. Для кандидата проверьте отдельно последний стабильный выпуск и предыдущий кандидат. Для сетевого теста amd64 извлеките бинарник из проверяемого DEB, как в [примере](PORTS.md). В первом и десятом циклах проверяется автоматическое обнаружение обрыва и возврата, в циклах 2–9 после изменения маршрутов вызывается refresh. Без предыдущего пакета откат не проверяется.

Сохраняйте журнал отдельно для каждой архитектуры и редакции. После сверки извлечённого ELF скрипт `ports/provenance.sh` выводит коммит, цель, версии инструментов, признаки Cargo, правила подстановки путей, хеш флагов и SHA-256 для Cargo.lock, ELF, DEB и архива. Для вывода о воспроизводимости сравните две чистые сборки в одной среде. Вариант cli собирается с --no-default-features с Web и TUI, но без трея.

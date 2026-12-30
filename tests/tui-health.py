"""Drive the real TUI on a PTY. Only a private Unix socket, never a live service."""
import json
import os
import pty
import select
import socket
import subprocess
import sys
import tempfile
import termios
import time


def check(lang, size):
    ru = lang == "ru"
    with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as server:
        path = tmp + "/fixture.sock"
        server.bind(path)
        server.listen()
        master, slave = pty.openpty()
        termios.tcsetwinsize(slave, size)
        proc = subprocess.Popen(
            [sys.argv[1], "--lang", lang, "tui"], stdin=slave, stdout=slave, stderr=slave,
            env=dict(os.environ, SPLITTUN_SOCKET=path, TERM="xterm"),
        )
        os.close(slave)

        def expect(text, timeout=3):
            data = b""
            until = time.monotonic() + timeout
            while text.encode() not in data:
                if not select.select([master], [], [], max(0, until - time.monotonic()))[0]:
                    raise AssertionError((text, data.decode(errors="replace")))
                data += os.read(master, 16384)
            return data.decode(errors="replace")

        def request(op="health", timeout=3, **fields):
            server.settimeout(timeout)
            conn, _ = server.accept()
            conn.settimeout(2)
            with conn.makefile("rb") as stream:
                query = json.loads(stream.readline())
            assert query == {"op": op, "locale": lang, **fields}, query
            return conn

        def reply(conn, data, kind="health"):
            with conn:
                conn.sendall(json.dumps({"type": kind, "data": data}).encode() + b"\n")

        def row(name, stamp="13:02:03"):
            return dict(group=name, interface="vpn0", exit=dict(mode="primary", interface="vpn0"),
                        state="unknown", observation="route_present", failure_streak=0,
                        success_streak=0, last_checked_utc="2026-12-30T" + stamp + ".123Z",
                        last_full_success_utc=None, age_seconds=1, fresh=True)

        def send(keys):
            os.write(master, keys)

        try:
            main = "m мониторинг" if ru else "m monitor"
            reply(request("status"), dict(revision=5, draft={"rules": []}, active=None,
                                          interfaces=[], mode="demo", installed=False, warnings=[]), "status")
            expect(main)
            send(b"m")
            first = request()
            start = time.monotonic()
            reply(first, dict(mode="routes", groups=[row("Work"), row("Full")]))
            expect("Локальный маршрут есть" if ru else "Local route present")
            # No keypress: the next request must arrive via the actual 5s timer.
            second = request(timeout=9)
            elapsed = time.monotonic() - start
            assert 4.9 <= elapsed < 9, elapsed
            held = dict(row("Work", "13:02:08"),exit=dict(mode="backup",interface="vpn1"),
                        failback=dict(delay_left=17,stable_left=9))
            reply(second, dict(mode="routes", groups=[row("Full"), held]))
            page = expect("13:02:08")
            assert "› Work" in page and "2/2" in page, page
            assert ("Пауза 17 с · стабильность 9 с" if ru else "Hold 17s · stability 9s") in page, page
            send(b"\x1b[A")
            expect("› Full")
            send(b"h")
            reply(request("health_events",group="Full",limit=20,before=None),
                  [dict(sequence=7,timestamp="2026-12-30T13:01:00.000Z",group="Full",
                        previous="waiting",new="route_present")], "health_events")
            expect("#7")
            send(b"h")
            reply(request(),dict(mode="routes",groups=[row("Full")]))
            expect("› Full")
            send(b"\x1bOQ")  # F2
            expect("Приостановить мониторинг?" if ru else "Pause monitoring?")
            send(b"\x1b")
            expect("› Full")
            assert not select.select([server], [], [], 0.1)[0]
            send(b"\x1bOQ")
            expect("Приостановить мониторинг?" if ru else "Pause monitoring?")
            send(b"\r")
            reply(request("set_group_monitor",group="Full",interface="vpn0",paused=True),
                  dict(mode="routes",groups=[dict(row("Full"),paused=True,fresh=False,
                       last_checked_utc=None,observation=None)]))
            expect("Мониторинг приостановлен" if ru else "Monitoring paused")
            send(b"r")
            reply(request(), dict(mode="routes", groups=[dict(row("Full"), fresh=False, age_seconds=30)]))
            # A manual refresh first repaints the current frame while the
            # request is pending. Inspect only the frame with the new reply.
            page = expect("Данные устарели" if ru else "Stale data").rsplit("\x1b[2J", 1)[-1]
            assert "Local route present" not in page and "Локальный маршрут есть" not in page
            send(b"r")
            reply(request(), dict(mode="routes", groups=[]))
            expect("Нет активных назначений групп" if ru else "No active group assignments")
            send(b"r")
            reply(request(), "unknown variant `health`", "error")
            expect("Нет данных мониторинга" if ru else "Monitoring unavailable")
            send(b"r")
            reply(request(), dict(mode="off", groups=[]))
            expect("Мониторинг выключен" if ru else "Monitoring is off")
            initial = dict(failback_delay=0,primary_stable=0)
            chosen = dict(failback_delay=30,primary_stable=15)
            def timers(locked=False):
                send(b"\x1bOR")  # F3
                reply(request("failback_settings"), dict(timers=initial,locked=locked), "failback_settings")
                expect("[0]")
            def back():
                send(b"\x1b")
                reply(request(), dict(mode="off",groups=[]))
                expect("Мониторинг выключен" if ru else "Monitoring is off")
            timers()
            send(b"3601\r\r")
            expect("Введите число" if ru else "Enter a number")
            assert not select.select([server], [], [], 0.1)[0]
            back()
            timers(True)
            send(b"15\r\r")
            assert not select.select([server], [], [], 0.1)[0]
            back()
            for save in (False,True):
                timers()
                send(b"30\t15\r")
                expect("Enter сохранить" if ru else "Enter save")
                assert not select.select([server], [], [], 0.1)[0]
                if save:
                    send(b"\r\r")
                    reply(request("set_failback",expected=initial,timers=chosen),dict(timers=chosen,locked=False),"failback_settings")
                    expect("Таймеры сохранены" if ru else "Timers saved")
                back()
            print("PASS: F3 invalid input, locked, cancel, confirm once, monitor off", lang)
            send(b"r")
            delayed = request()
            send(b"rrrax")
            assert not select.select([server], [], [], 0.15)[0], "overlapping or mutating request"
            send(b"q")
            expect(main, timeout=1)
            send(b"m")
            expect("Загрузка" if ru else "Loading")
            reply(delayed, dict(mode="routes", groups=[row("OLD_REPLY")]))
            reply(request(), dict(mode="routes", groups=[row("Current")]))
            assert "OLD_REPLY" not in expect("› Current")
            send(b"\x1b")
            expect(main)
            send(b"q")
            assert proc.wait(timeout=2) == 0
            assert not select.select([server], [], [], 0)[0]
            print(f"PASS: TUI health {lang} {size[1]}x{size[0]}, auto {elapsed:.2f}s, "
                  "UTC, history, F2 cancel/confirm, read-only polls, stale, retry and late reply")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            os.close(master)


check("ru", (12, 40))
check("en", (24, 80))

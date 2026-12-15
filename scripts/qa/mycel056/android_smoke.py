"""Installed Android check. Uses only an offline, disposable emulator and fixture data."""
import base64
import os
import re
import subprocess as sp
import time
from pathlib import Path
import xml.etree.ElementTree as ET

APP = "org.mycel.app"
PROFILE = "Моё пространство"
QA_DRAFT = "175249"


def adb(*args: str, binary=False):
    p = sp.run(["adb", *map(str, args)], stdout=sp.PIPE, stderr=sp.PIPE, stdin=sp.DEVNULL, timeout=35)
    if p.returncode:
        raise RuntimeError("ADB operation failed: " + str(args[0]))
    return p.stdout if binary else p.stdout.decode("utf-8", "replace").strip()


def sh(*args):
    return adb("shell", *args)


def check(value, case):
    if not value:
        raise AssertionError(case)
    print("PASS", case, flush=True)


def top():
    m = re.search(r"ResumedActivity[^\n]*? u0 ([\w.]+)/", sh("dumpsys", "activity", "activities"), re.I)
    return m[1] if m else ""


def pid():
    s = sh("pidof", APP)
    assert re.fullmatch(r"\d+", s), "Mycel activity process absent"
    return s


def tree(package=APP):
    for attempt in range(4):
        path = "/data/local/tmp/mycel-qa-tree.xml"
        try:
            if "dumped" not in sh("uiautomator", "dump", path):
                continue
            nodes = list(ET.fromstring(adb("exec-out", "cat", path, binary=True)).iter("node"))
            return [n.attrib for n in nodes if n.get("bounds") and (package is None or n.get("package") == package)]
        except (ET.ParseError, RuntimeError, sp.TimeoutExpired):
            if attempt == 3:
                raise
            time.sleep(0.6)
    raise AssertionError("No current accessibility tree")


def fields(nodes):
    return [n for n in nodes if n["class"].endswith("EditText") and n.get("enabled") == "true" and visible(n)]


def values(n):
    return [n.get(k, "").strip() for k in ("text", "content-desc", "hint")]


def visible(n):
    bounds = [int(x) for x in re.findall(r"-?\d+", n.get("bounds", ""))]
    return len(bounds) == 4 and bounds[0] < bounds[2] and bounds[1] < bounds[3]


def find(nodes, label, prefix=False):
    nodes = [n for n in nodes if visible(n)]
    if prefix:
        matches = [n for n in nodes if any(v.startswith(label) for v in values(n))]
    else:
        matches = [n for n in nodes if label in values(n)]
    return next((n for n in matches if n.get("clickable") == "true"), matches[0] if matches else None)


def wait(label, prefix=False, package=APP, rounds=7):
    for _ in range(rounds):
        if package == APP and "permissioncontroller" in top():
            key("KEYCODE_BACK")
        n = find(tree(package), label, prefix)
        if n:
            return n
        time.sleep(0.6)
    raise AssertionError("Expected control unavailable: " + label)


def center(n):
    a, b, c, d = map(int, re.findall(r"-?\d+", n["bounds"]))
    assert c > a and d > b
    return (a + c) // 2, (b + d) // 2


def tap(n):
    sh("input", "tap", *center(n))
    time.sleep(0.5)


def key(label):
    sh("input", "keyevent", label)
    time.sleep(0.45)


def ime():
    match = re.search(r"\bmInputShown=(true|false)\b", sh("dumpsys", "input_method"))
    assert match, "No Android IME state"
    return match[1] == "true"


def fold_ime():
    if ime():
        key("KEYCODE_BACK")


def enter(n, value):
    tap(n)
    sh("input", "text", value)
    fold_ime()


def expect_ime(visible, draft=None):
    for _ in range(5):
        ui = tree()
        desired = find(ui, "Скрыть клавиатуру" if visible else "Показать клавиатуру")
        opposite = find(ui, "Показать клавиатуру" if visible else "Скрыть клавиатуру")
        if ime() == visible and desired and not opposite:
            edits = [n for n in fields(ui) if n.get("password") != "true"]
            field = find(edits, "Сообщение") or (edits[0] if len(edits) == 1 else None)
            assert field and (draft is None or draft in values(field)), "Draft lost"
            if visible:
                assert field.get("focused") == "true", "Composer focus lost"
            if draft is not None:
                assert not find([x for x in ui if not x["class"].endswith("EditText")], draft), "Draft sent unexpectedly"
            return desired, field
        time.sleep(0.5)
    raise AssertionError("Android IME window did not reach expected visibility")


def menu():
    tap(wait("Главное меню"))
    return wait("Закрыть меню")


def settings():
    menu()
    tap(wait("Настройки"))
    return wait("Закрыть настройки")


def dismiss_wizard():
    if not find(tree(), "Чтобы уведомления приходили"):
        return
    node = find(tree(), "Готово")
    if not node:
        w, h = map(int, sh("wm", "size").split()[-1].split("x"))
        sh("input", "swipe", w // 2, 3 * h // 4, w // 2, h // 3, 440)
        node = wait("Готово")
    tap(node)


def masked_fields(rounds=12):
    # The embedded WebView can omit accessible names for secure fields.
    # Identify the two genuine masked editors by Android semantics and position;
    # never log their text, fake an input, or bypass a real unlock.
    ui = []
    for _ in range(rounds):
        assert top() == APP, "Mycel lost foreground while opening synthetic lock screen"
        ui = tree()
        result = sorted([n for n in fields(ui) if n.get("password") == "true"], key=lambda n: center(n)[1])
        if len(result) == 2 and center(result[0]) != center(result[1]):
            return result
        time.sleep(0.45)
    print("Masked field diagnostics only: editors=%d, secure=%d, continue=%s, create=%s, app_alive=%s, ime=%s" % (
        len(fields(ui)), sum(n.get("password") == "true" for n in fields(ui)),
        bool(find(ui, "Продолжить")), bool(find(ui, "Создать пространство")), bool(pid()), ime()), flush=True)
    raise AssertionError("Expected two real Android secure editors at the regular local lock screen")


def open_space():
    tap(wait("Создать пространство", rounds=12))
    password = "fixture" + os.urandom(10).hex()
    secure = masked_fields()
    enter(secure[0], password)
    enter(masked_fields()[1], password)
    del password
    tap(wait("Продолжить"))
    for _ in range(10):
        nodes = tree()
        display = find(nodes, "Как вас зовут?")
        if not display and find(nodes, "Остался один шаг"):
            edits = [n for n in fields(nodes) if n.get("password") != "true"]
            display = edits[0] if len(edits) == 1 else None
        if display:
            enter(display, "QAAndroidFixture")
            break
        time.sleep(1)
    else:
        raise AssertionError("Local profile setup inaccessible")
    tap(wait("Создать пространство"))
    time.sleep(3)
    dismiss_wizard()
    wait(PROFILE, prefix=True, rounds=12)
    check(top() == APP, "Offline encrypted local profile created through the installed app")


def profile_photo():
    png = Path(os.environ["RUNNER_TEMP"]) / "QA-Portrait.png"
    png.write_bytes(base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAALgAAADECAIAAACjsXwqAAAC6ElEQVR42u3dwU1cQRBF0U+rI2HlrUMhJkIgEEJxBo7FeywLBjG43utz90Z0caZ6vgHx8OP55ZLeaxmBQBEoAkWgCBSBIoEiUASKQBEoAkWgSKAIFIEiUASKQBEoEigCRaAIFIEiUASKBIpAESgCRaAIFNW3Tz786+OvW//J0++foJBx80c4x82G46s+eDeaDQc0J0L5L0T+9Wk0cdl8fMNnVSBmI2LBlEOJIFLDZSOCSyGUaCLRXBYlTtSzUfqIxK2WRYkzNkA5QUnESbfBuYaCN8qBSoaffZmUCURCoWTmHJbpsBIGhZLJM1kmwkoMFErmz2eZAisBUChJmZVfANN4KNZJ0MQWJazMhUJJ3PS8R9FUKNZJ4gwXJay4epQJxTrJnaeNomFQrJPoqdoomgTFOkmfrY2iMVCsk4IJ2ygCRUFQ3Dsdt4+NIlCUAsW9U3P72CgCRRFQ3DtNt4+NIlAEikARKALFI0/3g4+NIlAEikARKAJFoEigCBSBIlAEikARKNL9oAT9Mfmy7jR5G0WgCBSBIlAEigef4kceG0WgKAiK26fj3rFRBIqyoLh9Cu4dG0WgKA6K26dgwjaKJkGxVNJna6NoGBRLJXqqNormQbFUcudpo2gkFEsldJKr/oSUuHrUDsVSiZveOuq0lERePawETcx7FCVAsVRSZrUOPz8lSVcPK/Pns8yCkrA3s6xMnskyF0oiH49ZmTmHZUYmkArlcCszz76Hz+uov3Y6+eWxzM5JG6AcYmX+GXfQHCuvoZSXwTJTJ+rZKH2rJQ79zp1yKJfQvbjTX5RBXKKvzmAoQVwK3l3FQ3nzlRglpund9766GrJg+h7Q2qD8/XX6NjTd/zG4r/buiuac7zDs66TefF0/4ebYb2vv6+D84MvH8wtgAkWgCBSBIlAEigSKQBEoAkWgCBSBIoEiUASKQBEoAkWgSKAIFIEiUASKQBEoEigCRaAIFIEiUASKBIpAESgCRWP7AwHhAGU7DMcKAAAAAElFTkSuQmCC"))
    adb("push", png, "/sdcard/Download/QA-Portrait.png")
    menu()
    tap(wait("QAAndroidFixture", prefix=True))
    tap(wait("Выбрать фото профиля"))
    for _ in range(6):
        ui = tree(None)
        p = find(ui, "QA-Portrait.png")
        if p:
            tap(p)
            break
        choose_files = find(ui, "Обзор") or find(ui, "Browse")
        root = find(ui, "Показать корневые папки") or find(ui, "Show roots")
        downloads = find(ui, "Download") or find(ui, "Downloads")
        next_step = choose_files or downloads or root
        if next_step:
            tap(next_step)
        elif _ == 0:
            # OEM picker can implement the Files route under its three-dot menu.
            more = find(ui, "More options")
            if more:
                tap(more)
        time.sleep(0.8)
    else:
        raise AssertionError("Android file picker did not expose the prepared synthetic photo")
    wait("Фото профиля")
    tap(wait("Сохранить профиль"))
    wait("Убрать фото", prefix=True)
    tap(wait("Убрать фото", prefix=True))
    tap(wait("Сохранить профиль"))
    check(not find(tree(), "Убрать фото", True), "Android native picker, avatar save and removal")
    tap(wait("Закрыть настройки"))


def scroll_settings(forward=True):
    w, h = map(int, sh("wm", "size").split()[-1].split("x"))
    top_y, bottom_y = h // 3, 4 * h // 5
    start, end = (bottom_y, top_y) if forward else (top_y, bottom_y)
    sh("input", "swipe", w // 2, start, w // 2, end, 450)
    time.sleep(0.5)


def notification_flow():
    close = settings()
    w, _ = map(int, sh("wm", "size").split()[-1].split("x"))
    a, _, c, _ = map(int, re.findall(r"-?\d+", close["bounds"]))
    check(0 < a < c < w and sum(1 for n in tree() if visible(n) and
        n.get("clickable") == "true" and "Закрыть настройки" in values(n)) == 1,
        "Single settings close button remains inside Android viewport")
    for _ in range(3):
        ui = tree()
        if find(ui, "К разделам настроек") and find(ui, "Уведомления"):
            break
        # The Android WebView may publish the row as its title, its combined
        # label with the subtitle, or text nested inside its touch target.
        row = find(ui, "Уведомления") or find(ui, "Уведомления", prefix=True) or find(ui, "Звук, баннеры и фоновая связь")
        if row:
            tap(row)
        else:
            scroll_settings()
    ui = tree()
    assert find(ui, "К разделам настроек") and find(ui, "Уведомления"), "Notifications settings navigation did not open"
    check(True, "Android opened the actual dedicated notification settings page")
    test_button = "Проверить системное уведомление"
    for _ in range(4):
        ui = tree()
        target = find(ui, test_button) or find(ui, test_button, prefix=True)
        if target:
            tap(target)
            break
        # Only native Android controls from the expected child page are eligible.
        assert find(ui, "К разделам настроек") and find(ui, "Уведомления"), "Wrong page during notification scroll"
        scroll_settings()
    else:
        raise AssertionError("Android system notification control not visible after scrolling the correct page")
    for _ in range(6):
        dump = sh("dumpsys", "notification")
        if re.search(r"NotificationRecord[^\r\n]*?(?:pkg|package)=org\.mycel\.app\b", dump):
            break
        time.sleep(0.6)
    else:
        raise AssertionError("Android OS did not post the self-test notification")
    check(True, "Settings use real Android notification service (sound and OEM behavior not measured)")
    key("KEYCODE_BACK")
    wait("Закрыть настройки")
    assert not find(tree(), "К разделам настроек"), "Android Back did not return to settings groups"
    tap(wait("Закрыть настройки"))


def ime_flow():
    original = pid()
    tap(wait(PROFILE, prefix=True))
    sh("settings", "put", "secure", "show_ime_with_hard_keyboard", "1")
    fold_ime()
    control, _ = expect_ime(False)
    tap(control)
    expect_ime(True)
    sh("input", "text", QA_DRAFT)
    key("KEYCODE_DPAD_LEFT")
    key("KEYCODE_DPAD_LEFT")
    control, _ = expect_ime(True, QA_DRAFT)
    tap(control)
    control, _ = expect_ime(False, QA_DRAFT)
    tap(control)
    expect_ime(True, QA_DRAFT)
    sh("input", "text", "8")
    expect_ime(True, "1752849")
    key("KEYCODE_BACK")
    expect_ime(False, "1752849")
    check(pid() == original and top() == APP, "Native Android IME open/hide/reopen/Back retains unsent draft and caret")
    key("KEYCODE_BACK")
    wait("Главное меню")


def restart_existing_profile():
    # Only the disposable installed fixture. Don't clear its data; require the
    # real remembered encrypted account to reopen before the independent phase.
    sh("am", "force-stop", APP)
    result = sh("am", "start", "-W", "-a", "android.intent.action.MAIN", "-c",
                "android.intent.category.LAUNCHER", "-n", APP + "/.MainActivity")
    assert "Status: ok" in result, "Synthetic Android activity restart failed"
    time.sleep(4)
    wait(PROFILE, prefix=True, rounds=12)
    check(top() == APP, "Remembered encrypted Android profile reopened without a password prompt")


def main():
    check(sh("settings", "get", "global", "airplane_mode_on") == "1"
          and re.search(r"Active default network:\s*(?:none|null|-1)", sh("dumpsys", "connectivity"), re.I),
          "Emulator has no external network")
    open_space()
    original = pid()
    menu()
    theme = wait("Ночная тема")
    for _ in range(12):
        sh("input", "tap", *center(theme))
        time.sleep(0.15)
    check(pid() == original, "Twelve physical theme taps on native Android retained same process")
    tap(wait("Аккаунты"))
    wait("Добавить аккаунт")
    check(True, "Android account chooser expands and exposes the add account action")
    tap(wait("Закрыть меню"))
    failures = []
    for i, (name, scenario) in enumerate([("notifications", notification_flow), ("IME", ime_flow), ("avatar", profile_photo)]):
        try:
            if i > 0:
                restart_existing_profile()
            same = pid()
            scenario()
            check(top() == APP and pid() == same, "Native activity remains alive after " + name)
        except (AssertionError, RuntimeError, sp.TimeoutExpired) as e:
            print("FAILED " + name + ": " + str(e).splitlines()[0][:180], flush=True)
            if name == "notifications":
                try:
                    ui = tree()
                    tokens = ["Настройки", "Уведомления", "К разделам настроек",
                              "Уведомления Android", "Звук и баннеры в настройках Android",
                              "Проверить системное уведомление"]
                    print("Known controls present: " + ",".join(str(i + 1) for i, token in enumerate(tokens) if find(ui, token)) +
                          "; app foreground=" + str(top() == APP), flush=True)
                except Exception:
                    print("No additional safe accessibility diagnostics", flush=True)
            failures.append(name)
    assert not failures, "Unverified native Android checks: " + ", ".join(failures)


if __name__ == "__main__":
    main()

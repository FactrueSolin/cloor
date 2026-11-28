"""Optional browser UI smoke test: Python + Pillow + Playwright Chromium.

Run from the repository root: python tests/browser_smoke.py
Serves web/ statically; analysis and PNG export run in browser WASM, so
web/wasm must contain the built artifacts (committed; see README to rebuild).
Paste/drop events use image File objects; native OS clipboard access is not tested.
"""

import argparse
import base64
import functools
import http.server
import io
from pathlib import Path
import socket
import struct
import threading
import time
import urllib.request
import zlib

from PIL import Image
from playwright.sync_api import expect, sync_playwright


def png(color, size=(12, 8)):
    output = io.BytesIO()
    Image.new("RGBA", size, color).save(output, format="PNG")
    return output.getvalue()


def png16_rgba(rows, size):
    """Hand-built 16-bit RGBA PNG; Pillow only writes 8-bit RGBA."""
    width, height = size
    raw = b"".join(
        b"\x00" + b"".join(struct.pack(">HHHH", *pixel) for pixel in row)
        for row in rows
    )

    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))

    header = struct.pack(">IIBBBBB", width, height, 16, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def start_static_server(root):
    class Handler(http.server.SimpleHTTPRequestHandler):
        extensions_map = {
            **http.server.SimpleHTTPRequestHandler.extensions_map,
            ".js": "text/javascript",
            ".wasm": "application/wasm",
        }

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", 3000), functools.partial(Handler, directory=str(root / "web"))
    )
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def upload(page, data, name="study.png"):
    page.locator("#file-input").set_input_files(
        {"name": name, "mimeType": "image/png", "buffer": data}
    )


def wait_for_result(page):
    expect(page.locator("#download")).to_be_enabled()
    expect(page.locator("#status")).to_have_attribute("data-tone", "success")


def check_layout(page, width):
    page.set_viewport_size({"width": width, "height": 900})
    assert page.evaluate(
        "document.documentElement.scrollWidth <= window.innerWidth"
    ), f"Horizontal overflow at {width}px"
    assert page.evaluate("""() => {
      return [...document.querySelectorAll('button, .wordmark')].every(el => {
        if (!el.getClientRects().length) return true;
        const range = document.createRange();
        range.selectNodeContents(el);
        const tops = new Set([...range.getClientRects()].map(r => Math.round(r.top)));
        return tops.size <= 1;
      });
    }"""), f"Wrapped control at {width}px"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("target/browser-smoke"))
    parser.add_argument("--existing-backend", action="store_true",
                        help="Use a running static server on port 3000 that serves web/; do not start or stop it")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[1]
    with socket.socket() as probe:
        running = probe.connect_ex(("127.0.0.1", 3000)) == 0
        assert running == args.existing_backend, (
            "Port 3000 must be free, or use --existing-backend with a running static server"
        )
    server = None
    if not args.existing_backend:
        server = start_static_server(root)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen("http://127.0.0.1:3000", timeout=0.2).close()
                break
            except OSError:
                time.sleep(0.05)
        else:
            raise AssertionError("Server did not become ready")

        with sync_playwright() as playwright:
            browser = playwright.chromium.launch()
            context = browser.new_context(accept_downloads=True)
            page = context.new_page()
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.add_init_script("""Object.defineProperty(navigator, 'clipboard', {
              value: {writeText: async value => {window.copiedHex = value;}}
            });""")
            page.goto("http://127.0.0.1:3000")
            expect(page.locator("#download")).to_be_disabled()
            for width in [320, 375, 414, 768, 1280]:
                check_layout(page, width)
            print("PASS empty layout at 320/375/414/768/1280px")

            upload(page, png((160, 130, 110, 255)), "<study>.png")
            wait_for_result(page)
            expect(page.locator("#average-hex")).to_have_text("#A0826E")
            expect(page.locator("#source-size")).to_have_text("12 × 8 px")
            expect(page.locator("#filename")).to_have_text("<study>.png")
            for width in [320, 375, 414, 768, 1280]:
                check_layout(page, width)
            page.screenshot(path=str(args.output / "workbench-desktop.png"), full_page=True)
            page.set_viewport_size({"width": 375, "height": 900})
            page.screenshot(path=str(args.output / "workbench-mobile.png"), full_page=True)
            for kind in ["average", "complement"]:
                value = page.locator(f"#{kind}-hex").inner_text()
                page.locator(f"#copy-{kind}").click()
                expect(page.locator(f"#copy-{kind}")).to_have_text("已复制 ✓")
                assert page.evaluate("window.copiedHex") == value
            print("PASS upload, result layouts, safe filename, copy handler")

            complement = page.locator("#complement-hex").inner_text()
            with page.expect_download() as download:
                page.locator("#download").click()
            download.value.save_as(str(args.output / "complement.png"))
            with Image.open(args.output / "complement.png") as image:
                assert image.size == (12, 8)
                expected = tuple(int(complement[i:i + 2], 16) for i in [1, 3, 5])
                assert set(image.convert("RGB").getdata()) == {expected}
            print("PASS real PNG download dimensions and every pixel")

            page.locator("#reset").click()
            expect(page.locator("#download")).to_be_disabled()
            encoded = base64.b64encode(png((255, 0, 0, 255), (7, 5))).decode()
            page.evaluate("""encoded => {
              const bytes = Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
              const clipboard = new DataTransfer();
              clipboard.items.add(new File([bytes], 'pasted.png', {type: 'image/png'}));
              document.dispatchEvent(new ClipboardEvent('paste', {
                clipboardData: clipboard, bubbles: true, cancelable: true
              }));
            }""", encoded)
            wait_for_result(page)
            expect(page.locator("#average-hex")).to_have_text("#FF0000")
            expect(page.locator("#source-size")).to_have_text("7 × 5 px")
            expect(page.locator("#gamut-note")).to_contain_text("已降低彩度")
            print("PASS simulated image paste through browser WASM and gamut notice")

            encoded = base64.b64encode(png((128, 128, 128, 255))).decode()
            page.evaluate("""encoded => {
              const bytes = Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
              const data = new DataTransfer();
              data.items.add(new File([bytes], 'dropped.png', {type: 'image/png'}));
              document.dispatchEvent(new DragEvent('drop', {
                dataTransfer: data, bubbles: true, cancelable: true
              }));
            }""", encoded)
            wait_for_result(page)
            expect(page.locator("#average-hex")).to_have_text("#808080")
            expect(page.locator("#complement-hex")).to_have_text("#808080")
            print("PASS simulated drop and neutral gray rule")

            upload(page, png((255, 0, 0, 0)))
            expect(page.locator("#status")).to_have_attribute("data-tone", "error")
            expect(page.locator("#status")).to_contain_text("完全透明")
            expect(page.locator("#download")).to_be_disabled()
            upload(page, b"not a valid PNG")
            expect(page.locator("#status")).to_have_attribute("data-tone", "error")
            expect(page.locator("#retry")).to_be_visible()
            upload(page, png((160, 130, 110, 255)))
            wait_for_result(page)
            expect(page.locator("#average-hex")).to_have_text("#A0826E")
            expect(page.locator(".history-row")).to_have_count(4)
            page.reload()
            expect(page.locator(".history-row")).to_have_count(4)
            expect(page.locator("#download")).to_be_disabled()
            for index in range(4):
                page.locator(".history-select input").nth(index).check()
            expect(page.locator(".comparison-card")).to_have_count(4)
            note = "海边的晚霞\n<img src=x onerror=alert(1)>"
            page.locator('[data-history-action="note"]').first.click()
            expect(page.locator("#note-input")).to_be_focused()
            expect(page.locator("#note-input")).to_have_attribute("maxlength", "500")
            page.locator("#note-input").fill(note)
            for width in [320, 375, 414, 768, 1280]:
                check_layout(page, width)
            page.locator("#note-form").get_by_role("button", name="保存备注").click()
            expect(page.locator("#note-dialog")).not_to_be_visible()
            expect(page.locator(".history-row").first.locator(".card-note")).to_have_text(note)
            expect(page.locator(".comparison-card").first.locator(".card-note")).to_have_text(note)
            assert page.locator(".card-note img").count() == 0
            expect(page.locator('[data-history-action="note"]').first).to_be_focused()
            page.locator('[data-history-action="note"]').first.click()
            page.locator("#note-input").fill("不要保存")
            page.locator("#note-cancel").click()
            expect(page.locator(".history-row").first.locator(".card-note")).to_have_text(note)
            page.locator('[data-history-action="note"]').first.click()
            page.locator("#note-input").fill("Esc 取消")
            page.keyboard.press("Escape")
            expect(page.locator("#note-dialog")).not_to_be_visible()
            page.reload()
            expect(page.locator(".history-row").first.locator(".card-note")).to_have_text(note)
            for index in range(4):
                page.locator(".history-select input").nth(index).check()
            print("PASS multiline card notes, safe text, persistence, cancel/Esc, dialog layout and focus")
            for width in [320, 375, 414, 768, 1280]:
                check_layout(page, width)
            page.screenshot(path=str(args.output / "history-desktop.png"), full_page=True)
            page.set_viewport_size({"width": 375, "height": 900})
            page.screenshot(path=str(args.output / "history-mobile.png"), full_page=True)
            # Restore the original study, not the most recent analysis, and export it.
            page.locator(".history-actions").last.get_by_text("恢复配色").click()
            wait_for_result(page)
            expect(page.locator("#filename")).to_have_text("<study>.png")
            expect(page.locator("#preview")).to_be_hidden()
            expect(page.locator("#preview-fallback")).to_contain_text("未保存原图")
            page.locator("#copy-average").click()
            assert page.evaluate("window.copiedHex") == "#A0826E"
            with page.expect_download() as restored_download:
                page.locator("#download").click()
            restored_download.value.save_as(str(args.output / "history-complement.png"))
            with Image.open(args.output / "history-complement.png") as image:
                assert image.size == (12, 8)
                assert set(image.convert("RGB").getdata()) == {expected}
            expect(page.locator(".history-row")).to_have_count(4)
            page.locator("#reset").click()
            expect(page.locator(".history-row")).to_have_count(4)
            expect(page.locator(".comparison-card")).to_have_count(4)
            upload(page, png((20, 100, 200, 255)), "fifth.png")
            wait_for_result(page)
            page.locator(".history-select input").first.click()
            expect(page.locator(".history-select input").first).not_to_be_checked()
            expect(page.locator("#history-notice")).to_contain_text("最多")
            expect(page.locator(".comparison-card")).to_have_count(4)
            page.locator(".history-row").last.get_by_role("button", name="删除", exact=False).click()
            expect(page.locator(".history-row")).to_have_count(4)
            expect(page.locator(".comparison-card")).to_have_count(3)
            assert page.evaluate("document.activeElement.matches('.history-select input')")
            page.reload()
            expect(page.locator(".history-row")).to_have_count(4)
            # A full history evicts the oldest records; restoration does not add one.
            for index in range(22):
                upload(page, png((index, 80, 120, 255)), f"limit-{index}.png")
                wait_for_result(page)
            expect(page.locator(".history-row")).to_have_count(20)
            expect(page.locator(".history-name").first).to_contain_text("limit-21.png")
            expect(page.locator(".history-name").last).to_contain_text("limit-2.png")
            page.once("dialog", lambda dialog: dialog.dismiss())
            page.locator("#clear-history").click()
            expect(page.locator(".history-row")).to_have_count(20)
            page.once("dialog", lambda dialog: dialog.accept())
            page.locator("#clear-history").click()
            expect(page.locator(".history-row")).to_have_count(0)
            expect(page.locator("#download")).to_be_enabled()
            page.reload()
            expect(page.locator("#history-empty")).to_be_visible()
            print("PASS history persistence, four-way responsive comparison, restore/copy/export, reset, delete, limit and clear confirmation")

            other = context.new_page()
            other.goto("http://127.0.0.1:3000")
            upload(other, png((10, 80, 100, 255)), "other-tab.png")
            wait_for_result(other)
            expect(page.locator(".history-row")).to_have_count(1)
            page.locator(".history-select input").focus()
            upload(page, png((40, 80, 100, 255)), "this-tab.png")
            wait_for_result(page)
            expect(other.locator(".history-row")).to_have_count(2)
            assert page.evaluate("document.activeElement.matches('.history-select input')")
            other.locator('[data-history-action="note"]').first.click()
            other.locator("#note-input").fill("来自另一个标签页")
            other.locator("#note-form").get_by_role("button", name="保存备注").click()
            expect(page.locator(".history-row").first.locator(".card-note")).to_have_text("来自另一个标签页")
            page.locator('[data-history-action="note"]').first.click()
            page.locator("#note-input").fill("")
            page.locator("#note-form").get_by_role("button", name="保存备注").click()
            expect(other.locator(".card-note")).to_have_count(0)
            page.locator('[data-history-action="note"]').last.click()
            page.locator("#note-input").fill("记录删除后不能复活")
            other.locator(".history-row").last.get_by_role("button", name="删除", exact=False).click()
            expect(page.locator(".history-row")).to_have_count(1)
            expect(page.locator("#note-input")).to_have_value("记录删除后不能复活")
            page.locator("#note-form").get_by_role("button", name="保存备注").click()
            expect(page.locator("#history-notice")).to_contain_text("无法保存备注")
            expect(page.locator(".history-row")).to_have_count(1)
            page.once("dialog", lambda dialog: dialog.accept())
            page.locator("#clear-history").click()
            expect(other.locator(".history-row")).to_have_count(0)
            upload(other, png((10, 80, 100, 255)), "after-clear.png")
            wait_for_result(other)
            expect(page.locator(".history-row")).to_have_count(1)
            page.once("dialog", lambda dialog: dialog.accept())
            page.locator("#clear-history").click()
            expect(other.locator(".history-row")).to_have_count(0)
            other.close()
            print("PASS cross-tab analysis/delete/clear synchronization and retained keyboard focus")
            print("PASS note synchronization, clearing and deletion during editing")

            # Corrupt storage and blocked writes must not break analysis or comparison.
            page.evaluate("localStorage.setItem('cloor.history.v1', '{broken')")
            page.reload()
            expect(page.locator("#history-notice")).to_contain_text("无法读取")
            page.evaluate("""() => {
              Storage.prototype.setItem = () => {throw new Error('storage blocked');};
            }""")
            upload(page, png((160, 130, 110, 255)), "session-only.png")
            wait_for_result(page)
            expect(page.locator(".history-row")).to_have_count(1)
            expect(page.locator("#history-notice")).to_contain_text("当前页面")
            page.locator(".history-select input").check()
            expect(page.locator(".comparison-card")).to_have_count(1)
            page.locator('[data-history-action="note"]').click()
            page.locator("#note-input").fill("仅当前页面")
            page.locator("#note-form").get_by_role("button", name="保存备注").click()
            expect(page.locator("#history-notice")).to_contain_text("当前页面")
            expect(page.locator(".history-row .card-note")).to_have_text("仅当前页面")
            expect(page.locator(".comparison-card .card-note")).to_have_text("仅当前页面")
            # 16-bit channel/alpha precision must survive the browser WASM path.
            upload(page, png16_rgba([[(65535, 0, 0, 1), (0, 0, 65535, 2)]], (2, 1)), "sixteen-bit.png")
            wait_for_result(page)
            expect(page.locator("#average-hex")).to_have_text("#9C00D5")
            expect(page.locator("#source-size")).to_have_text("2 × 1 px")
            print("PASS 16-bit PNG low-alpha precision through browser WASM")
            assert not errors, errors
            print("PASS transparent/corrupt image errors and recovery; no JS errors")
            print("PASS corrupt/blocked storage graceful recovery")
            browser.close()
    finally:
        if server is not None:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    main()

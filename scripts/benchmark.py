#!/usr/bin/env python3
"""Time the MCP tools of one or more server binaries, as a client sees them.

    cargo build --release
    scripts/benchmark.py target/release/xcstrings-mcp [other-binary ...]

Every run starts a new server on a new copy of a generated catalog, so nothing is
cached between runs. Binaries take turns, and the table shows medians. The peak
memory is that of the whole session.
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

LOCALES = """de fr es it pl uk ja ko pt-BR nl sv da fi nb cs sk hu ro el tr ar he hi th vi
id ms ca hr zh-Hans""".split()
# Keys, translated languages, approximate length of a text.
SIZES = {
    "small": (600, 10, 40),
    "medium": (2_000, 10, 80),
    "large": (5_000, 10, 80),
    "huge": (10_000, 30, 60),
}
COLUMNS = ["parse", "untranslated", "validate", "first sync", "review queue", "submit 50"]


def unit(state, value):
    return {"stringUnit": {"state": state, "value": value}}


def catalog(keys, locales, length):
    """Every tenth text is missing in each language, every tenth is a draft."""
    strings = {}
    for index in range(keys):
        source = f"Text %lld of item {index} ".ljust(length, "x")
        texts = {"en": unit("translated", source)}
        for number, locale in enumerate(LOCALES[:locales]):
            slot = (index + number) % 10
            if slot:
                state = "needs_review" if slot == 1 else "translated"
                texts[locale] = unit(state, f"{locale} {source}")
        strings[f"screen.{index % 40}.item_{index}"] = {
            "extractionState": "manual",
            "localizations": dict(sorted(texts.items())),
        }
    return {"sourceLanguage": "en", "strings": strings, "version": "1.0"}


class Server:
    def __init__(self, binary, directory):
        self.process = subprocess.Popen(
            [binary], cwd=directory, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            # The largest catalog is over the default limit of 50 MB.
            env={**os.environ, "XCSTRINGS_MAX_FILE_SIZE_MB": "1024"},
        )
        self.last_id = 0
        client = {"name": "benchmark", "version": "1"}
        self.request("initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client,
        })
        self.send({"method": "notifications/initialized"})

    def send(self, message):
        line = json.dumps({"jsonrpc": "2.0", **message}) + "\n"
        self.process.stdin.write(line.encode())
        self.process.stdin.flush()

    def request(self, method, params):
        self.last_id += 1
        self.send({"id": self.last_id, "method": method, "params": params})
        while line := self.process.stdout.readline():
            message = json.loads(line)
            if message.get("id") == self.last_id:
                if "error" in message:
                    raise RuntimeError(message["error"])
                return message["result"]
        raise RuntimeError("the server stopped")

    def call(self, tool, **arguments):
        """Return the milliseconds until the response arrived, and its content."""
        start = time.perf_counter()
        result = self.request("tools/call", {"name": tool, "arguments": arguments})
        elapsed = (time.perf_counter() - start) * 1000
        text = result["content"][0]["text"]
        if result.get("isError"):
            raise RuntimeError(f"{tool}: {text}")
        return elapsed, json.loads(text)

    def close(self):
        """Return the peak memory in megabytes."""
        self.process.stdin.close()
        _, _, usage = os.wait4(self.process.pid, 0)
        self.process.returncode = 0
        self.process.stdout.close()
        bytes_per_unit = 1 if sys.platform == "darwin" else 1024
        return usage.ru_maxrss * bytes_per_unit / 1e6


def session(binary, source, skip_sync):
    with tempfile.TemporaryDirectory() as directory:
        path = shutil.copy(source, os.path.join(directory, "Localizable.xcstrings"))
        server = Server(binary, directory)
        times = {"parse": server.call("parse_xcstrings", file_path=path)[0]}
        times["untranslated"], page = server.call(
            "get_untranslated", locale="de", batch_size=50)
        times["validate"], _ = server.call("validate_translations", locale="de")
        if not skip_sync:
            # The first sync in the default mode is the heaviest: it asks for a review
            # of every existing translation and records its source.
            _, preview = server.call("sync_source_changes", dry_run=True)
            times["first sync"], _ = server.call(
                "sync_source_changes", dry_run=False, expected=preview["input_revisions"])
            times["review queue"], _ = server.call("get_review_queue", locale="de")
            _, page = server.call("get_untranslated", locale="de", batch_size=50)
        drafts = [{
            "key": item["key"], "locale": "de", "value": "Text %lld",
            "expected_source_version": item["source_version"],
        } for item in page["units"]]
        times["submit 50"], result = server.call(
            "submit_translations", translations=drafts, dry_run=False)
        if result["accepted"] != 50:
            raise RuntimeError(f"accepted {result['accepted']} of 50")
        return times, server.close()


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binaries", nargs="+")
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--sizes", nargs="+", choices=SIZES, default=list(SIZES))
    parser.add_argument("--skip-sync", action="store_true",
                        help="leave out source tracking, slow in versions before 4.0")
    options = parser.parse_args()
    binaries = [os.path.abspath(binary) for binary in options.binaries]
    for binary in binaries:
        version = subprocess.run([binary, "--version"], capture_output=True, text=True)
        print(version.stdout.strip(), binary, file=sys.stderr)

    print("| Catalog | " + " | ".join(f"{name}, ms" for name in COLUMNS) + " | peak, MB |")
    print("|---|" + "---:|" * (len(COLUMNS) + 1))
    with tempfile.TemporaryDirectory() as directory:
        for size in options.sizes:
            keys, locales, length = SIZES[size]
            source = os.path.join(directory, f"{size}.json")
            with open(source, "w", encoding="utf-8") as file:
                json.dump(catalog(keys, locales, length), file,
                          ensure_ascii=False, indent=2, separators=(",", " : "))
            runs = {binary: [] for binary in binaries}
            for _ in range(options.runs):
                for binary in binaries:
                    runs[binary].append(session(binary, source, options.skip_sync))
            label = f"{os.path.getsize(source) / 1e6:.1f} MB ({keys} keys × {locales})"
            for binary in binaries:
                cells = []
                for name in COLUMNS:
                    values = [times[name] for times, _ in runs[binary] if name in times]
                    cells.append(f"{statistics.median(values):.1f}" if values else "–")
                peak = statistics.median(memory for _, memory in runs[binary])
                print(f"| {label} | " + " | ".join(cells) + f" | {peak:.0f} |", flush=True)


if __name__ == "__main__":
    main()

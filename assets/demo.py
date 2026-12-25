"""The conversation in demo.gif. The assistant's lines are scripted; every tool call
goes to a real xcstrings-mcp, and the results shown are its answers."""
import json
import os
import subprocess
import tempfile
import time

DIM, BOLD, GREEN, RED, CYAN, END = (f"\033[{code}m" for code in (2, 1, 32, 31, 36, 0))
TEXTS = {
    "action.cancel": ("Cancel", "Abbrechen"),
    "action.save": ("Save", "Sichern"),
    "cart.items": (("%lld item", "%lld items"), None),
    "error.offline": ("You are offline", None),
    "home.welcome": ("Welcome back, %@", None),
    "settings.title": ("Settings", "Einstellungen"),
}


def unit(value):
    return {"stringUnit": {"state": "translated", "value": value}}


def localization(value):
    if isinstance(value, str):
        return unit(value)
    return {"variations": {"plural": dict(zip(("one", "other"), map(unit, value)))}}


def write_catalog():
    strings = {
        key: {"localizations": {
            language: localization(value)
            for language, value in (("de", german), ("en", english)) if value
        }}
        for key, (english, german) in TEXTS.items()
    }
    catalog = {"sourceLanguage": "en", "strings": strings, "version": "1.0"}
    with open("Localizable.xcstrings", "w", encoding="utf-8") as file:
        json.dump(catalog, file, ensure_ascii=False, indent=2)


class Server:
    def __init__(self):
        self.process = subprocess.Popen(
            ["xcstrings-mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True)
        self.last_id = 0
        self.request("initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "demo", "version": "1"}})
        self.send({"method": "notifications/initialized"})

    def send(self, message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def request(self, method, params):
        self.last_id += 1
        self.send({"id": self.last_id, "method": method, "params": params})
        while True:
            answer = json.loads(self.process.stdout.readline())
            if answer.get("id") == self.last_id:
                return answer["result"]

    def call(self, tool, **arguments):
        result = self.request("tools/call", {"name": tool, "arguments": arguments})
        return json.loads(result["content"][0]["text"])


def say(text, pause=0.0):
    print(text, flush=True)
    time.sleep(pause)


def tool(name, detail):
    say(f"\n{CYAN}●{END} {BOLD}{name}{END} {DIM}{detail}{END}", 0.5)


def coverage(server):
    tool("get_coverage", "")
    german = next(one for one in server.call("get_coverage")["locales"]
                  if one["locale"] == "de")
    done = round(german["percentage"] / 5)
    say(f"  de {GREEN}{'█' * done}{END}{DIM}{'░' * (20 - done)}{END} "
        f"{german['translated']} of {german['total_keys']} strings", 1)


def main():
    server = Server()
    server.call("parse_xcstrings", file_path="Localizable.xcstrings")
    preview = server.call("sync_source_changes", mode="adopt_existing")
    server.call("sync_source_changes", mode="adopt_existing", dry_run=False,
                expected=preview["input_revisions"])

    input(f"{BOLD}>{END} ")
    tool("get_untranslated", "locale: de")
    versions = {}
    for item in server.call("get_untranslated", locale="de")["units"]:
        versions[item["key"]] = item["source_version"]
        texts = " / ".join(leaf["source_text"] for leaf in item["leaves"])
        say(f"  {item['key']:<15}{DIM}{texts}{END}", 0.25)

    def submit(*drafts):
        tool("submit_translations", f"{len(drafts)} text{'s' * (len(drafts) > 1)}")
        result = server.call("submit_translations", dry_run=False, translations=[
            {"key": key, "locale": "de", "path": path, "value": value,
             "expected_source_version": versions[key]} for key, path, value in drafts])
        refused = {issue["key"]: issue["reason"] for issue in result["rejected"]}
        for key, _, value in drafts:
            mark = f"{RED}✗{END}" if key in refused else f"{GREEN}✓{END}"
            say(f"  {mark} {key:<15}{value}", 0.3)
            if key in refused:
                say(f"    {RED}{refused[key].split(': ', 1)[-1]}{END}", 1.6)

    submit(("cart.items", [{"plural": "one"}], "%lld Artikel"),
           ("cart.items", [{"plural": "other"}], "%lld Artikel"),
           ("error.offline", [], "Du bist offline"),
           ("home.welcome", [], "Willkommen zurück"))
    submit(("home.welcome", [], "Willkommen zurück, %@"))
    coverage(server)
    say("\nThe drafts are saved. They count once you have reviewed them.\n", 0.3)

    input(f"{BOLD}>{END} ")
    tool("get_review_queue", "locale: de")
    queue = server.call("get_review_queue", locale="de")["items"]
    say(f"  {len(queue)} drafts", 0.4)
    tool("approve_translations", f"{len(queue)} texts")
    report = server.call("approve_translations", dry_run=False, approvals=[
        {**item["destination"], "expected_source_version": item["source_version"],
         "expected_target_version": item["target_version"]} for item in queue])["report"]
    say(f"  {GREEN}✓{END} {report['accepted']} approved", 0.4)
    coverage(server)
    server.process.stdin.close()
    server.process.wait()
    time.sleep(4)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        os.chdir(directory)
        write_catalog()
        main()

"""Append one numbered row to TRIALS.md.

    python3 jit-bench/trial.py "what was tried" "what happened" 採用|不採用|保留|調査
    python3 jit-bench/trial.py --section "新しい節の見出し"
"""
import datetime, re, sys
from pathlib import Path

PATH = Path(__file__).with_name("TRIALS.md")
HEADER = "| # | 日付 | 試したこと | 結果 | 判定 |\n|---:|---|---|---|---|\n"


def main(args):
    text = PATH.read_text(encoding="utf8")
    if len(args) == 2 and args[0] == "--section":
        text = f"{text.rstrip()}\n\n## {args[1]}\n\n{HEADER}"
    elif len(args) == 3 and args[2] in ("採用", "不採用", "保留", "調査"):
        number = max(map(int, re.findall(r"^\| (\d+) \|", text, re.M)), default=0) + 1
        cells = " | ".join(arg.replace("|", "/").replace("\n", " ") for arg in args)
        text = f"{text.rstrip()}\n| {number} | {datetime.date.today():%m-%d} | {cells} |\n"
        print(number)
    else:
        raise SystemExit(__doc__)
    PATH.write_text(text, encoding="utf8")


main(sys.argv[1:])

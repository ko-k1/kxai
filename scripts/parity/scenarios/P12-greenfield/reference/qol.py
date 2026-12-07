"""qol: small terminal helpers."""

import argparse
import os


def up(levels: int, start: str) -> str:
    """The directory `levels` above `start`."""
    path = os.path.abspath(start)
    for _ in range(levels):
        path = os.path.dirname(path)
    return path


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="qol")
    commands = parser.add_subparsers(dest="command", required=True)
    up_command = commands.add_parser("up", help="print the path some directories up")
    up_command.add_argument("levels", type=int, nargs="?", default=1)
    args = parser.parse_args(argv)
    print(up(args.levels, os.getcwd()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

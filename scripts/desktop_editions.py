"""Version rules for desktop packaging."""
from datetime import date
import re

EDITIONS = ("test", "release", "setup")


def validate_official_version(version):
    if (not re.fullmatch(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}", version)
            or any(int(part) > 65535 for part in version.split("."))):
        raise ValueError("请输入三段数字，如 0.22.2，每段为 0–65535 且无多余的前导零。")
    return version


def resolve_versions(edition, current, override=None, *, day: date | None = None):
    if edition not in EDITIONS:
        raise ValueError(f"未知主程序构建类型：{edition}")
    if edition != "test":
        version = validate_official_version(current if override is None else override)
        return version, version
    if override is not None:
        raise ValueError("--version 仅用于 release 或 setup")
    if day is None:
        raise ValueError("测试版需要构建日期")
    base = validate_official_version(current)
    year = day.year % 100
    return (f"{base}-test.{year}.{day.month}.{day.day}",
            f"{base}_test_{year:02d}.{day.month:02d}.{day.day:02d}")


def is_development_version(version):
    return bool(version and (version.endswith("-dev") or re.fullmatch(
        r"[0-9]+\.[0-9]+\.[0-9]+-test\.[0-9]{1,2}\.[0-9]{1,2}\.[0-9]{1,2}", version)))

from dataclasses import dataclass


@dataclass
class File:
    name: str
    size: int


def biggest(files: list[File]) -> File:
    return max(files, key=lambda f: f.size)

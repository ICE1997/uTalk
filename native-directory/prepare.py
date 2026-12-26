"""Prepare the optional, standalone Windows contact directory service."""
from pathlib import Path
import hashlib
import shutil
import sys
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
CACHE = HERE.parent / ".local" / "nwt-deps"
REV = "85ce282dc8f447b45624cb8cab7b0305396e90f0"
UPSTREAM = f"https://raw.githubusercontent.com/skyjt/teahouse/{REV}/"
WHEEL = "pyenet-1.3.17-cp312-cp312-win_amd64.whl"


def artifact(name, url, digest):
    file = CACHE / name
    if not file.exists():
        with urllib.request.urlopen(url, timeout=120) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("Unexpected download: " + name)
        file.write_bytes(data)
    if hashlib.sha256(file.read_bytes()).hexdigest() != digest:
        raise ValueError("Unexpected cached file: " + name)
    return file


def prepare(out):
    out.mkdir(parents=True, exist_ok=True)
    CACHE.mkdir(parents=True, exist_ok=True)
    runtime = artifact("runtime.zip",
        "https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip",
        "4acbed6dd1c744b0376e3b1cf57ce906f9dc9e95e68824584c8099a63025a3c3")
    with zipfile.ZipFile(runtime) as package:
        for name in ("python.exe", "python312.dll", "python3.dll", "python312.zip",
                     "vcruntime140.dll", "vcruntime140_1.dll", "python312._pth",
                     "select.pyd", "pyexpat.pyd", "_socket.pyd", "LICENSE.txt"):
            package.extract(name, out)
    wheel = artifact(WHEEL, "https://files.pythonhosted.org/packages/c6/56/7a69099fc31afb1f8c95c8515419b6d5a87f831b71a58bdd5a3f060d91ec/" + WHEEL,
        "72f426f0d67191fb599b7f334a51455f69940eb92655c2722523f6ff5e4aea4b")
    with zipfile.ZipFile(wheel) as package:
        package.extract("enet.cp312-win_amd64.pyd", out)
        (out / "PyENet-LICENSE").write_bytes(package.read("pyenet-1.3.17.dist-info/LICENSE"))
    for name, url, digest in [
        ("ENet-LICENSE", "https://raw.githubusercontent.com/lsalzman/enet/v1.3.17/LICENSE",
         "77f94e3be39938801163844b8bf9a4f12badcc0da136e9886e7da14a816d74d3"),
        ("wire_codec.py", UPSTREAM + "native/nwt/wire_codec.py",
         "7b4212ee8bb4944ae96e525400733526788dbeae627129a06e32682977aee19d"),
        ("LICENSE", UPSTREAM + "LICENSE",
         "3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986"),
    ]:
        shutil.copyfile(artifact(name, url, digest), out / name)
    for name in ("directory.py", "README.md", "prepare.py", "test_directory.py"):
        shutil.copyfile(HERE / name, out / name)


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))

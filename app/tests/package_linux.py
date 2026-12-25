"""Read real Rune packages made with a tiny binary; no release app build needed.
Run from the repository root: python3 -m unittest discover -s app/tests -p 'package_linux.py'.
Linux only; needs the package script's prerequisites and access to pinned Rune sources.
"""
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest

APP = Path(__file__).resolve().parents[1]


@unittest.skipUnless(os.uname().sysname == 'Linux', 'Linux packaging')
class LinuxPackage(unittest.TestCase):
    def test_real_packages_with_standin_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / 'standin'
            binary.write_text('#!/bin/sh\necho stand-in\n')
            binary.chmod(0o755)
            out = root / 'packages'
            subprocess.run(['bash', str(APP / 'package-linux.sh'), '--binary', str(binary)],
                           env={**os.environ, 'YARD_PACKAGE_OUT': str(out)}, check=True)
            version = re.search(r'^version = "([^"]+)"', (APP / 'Cargo.toml').read_text(), re.M)[1]
            arch = 'amd64' if os.uname().machine == 'x86_64' else 'arm64'
            deb = out / f'yard-app_{version}_{arch}.deb'
            control = subprocess.check_output(['dpkg-deb', '-f', str(deb)], text=True)
            self.assertIn(f'Version: {version}\n', control)
            self.assertIn(f'Architecture: {arch}\n', control)
            self.assertIn('Depends: libc6 (>= 2.39), libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, mesa-vulkan-drivers\n', control)
            self.assertIn('Recommends: fonts-noto-cjk, fonts-noto-color-emoji\n', control)
            stage = root / 'deb'
            subprocess.run(['dpkg-deb', '-x', str(deb), str(stage)], check=True)
            files = {'usr/bin/yard-app', 'usr/share/applications/dev.yard.app.desktop'}
            for size in [16, 24, 32, 48, 64, 128, 256, 512]:
                name = f'usr/share/icons/hicolor/{size}x{size}/apps/dev.yard.app.png'
                files.add(name)
                png = (stage / name).read_bytes()
                self.assertEqual(png[:8], b'\x89PNG\r\n\x1a\n')
                self.assertEqual(struct.unpack('>II', png[16:24]), (size, size))
                self.assertEqual(png, (APP / f'icon/linux/{size}.png').read_bytes())
            actual = {str(p.relative_to(stage)) for p in stage.rglob('*') if p.is_file()}
            self.assertEqual(actual, files)  # No service, login item or package source.
            desktop = (stage / 'usr/share/applications/dev.yard.app.desktop').read_text()
            for line in ['Name=Yard', 'Exec=yard-app', 'Icon=dev.yard.app', 'StartupWMClass=dev.yard.app', 'Terminal=false']:
                self.assertIn(line + '\n', desktop)
            self.assertEqual(subprocess.check_output([stage / 'usr/bin/yard-app'], text=True), 'stand-in\n')
            archives = list(out.glob(f'yard-app-{version}-linux-*.tar.gz'))
            self.assertEqual(len(archives), 1)
            with tarfile.open(archives[0]) as archive:
                entries = [e for e in archive.getmembers() if e.isfile()]
                self.assertEqual({'/'.join(e.name.split('/')[1:]) for e in entries}, files)
                for entry in entries:
                    relative = '/'.join(entry.name.split('/')[1:])
                    self.assertEqual(archive.extractfile(entry).read(), (stage / relative).read_bytes())

    def test_packager_pin_mismatch_is_rejected_before_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = Path(tmp)
            for name in ['package-linux.sh', 'Cargo.toml', 'package-linux-rune-rev']:
                shutil.copy(APP / name, app / name)
            (app / 'package-linux-rune-rev').write_text('0' * 40 + '\n')
            run = subprocess.run(['bash', str(app / 'package-linux.sh'), '--binary', '/bin/true'], text=True, capture_output=True)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn('Packager commit differs', run.stderr)
            self.assertFalse((app / 'target').exists())

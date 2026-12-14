"""Compare release incremental settings on an isolated C3 project."""
import hashlib
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

mio = Path('target/debug/mio').resolve()
with tempfile.TemporaryDirectory() as root:
    project = Path(root) / 'dashboard'
    subprocess.run([mio, 'new', project, '--ui'], check=True)
    model = project / 'src/model.rs'
    original = model.read_text()
    for flag in ['0', '1']:
        env = dict(os.environ, CARGO_INCREMENTAL=flag, SOURCE_DATE_EPOCH='1700000000',
                   CARGO_NET_OFFLINE='true', CARGO_TARGET_DIR=root + '/target' + flag)
        results = []
        image = None
        hashes = set()
        for limit in range(10, 21):
            model.write_text(original.replace('MAX: u8 = 10;', f'MAX: u8 = {limit};'))
            start = time.perf_counter()
            image = Path(subprocess.check_output([mio, 'b', '--release'], cwd=project,
                         env=env, text=True).strip())
            results.append(1000 * (time.perf_counter() - start))
            hashes.add(hashlib.sha256(image.read_bytes()).digest())
        assert len(hashes) == 11, 'stale firmware'
        if image is None:
            raise RuntimeError('No firmware built')
        stamp = image.stat().st_mtime_ns
        subprocess.run([mio, 'b', '--release'], cwd=project, env=env, check=True)
        assert image.stat().st_mtime_ns == stamp, 'unexpected ELF rewrite'
        print(f'incremental={flag}: median edit {statistics.median(results[1:]):.1f} ms, 11 distinct images, no-op unchanged')

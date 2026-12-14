"""Linux offline benchmark. Run after cargo build; never touches a device."""
import os
import resource
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

mio = Path('target/debug/mio').resolve()
cmd = [mio, 'b', '--release']
cargo = ['cargo', 'build', '--release', '--target', 'riscv32imc-unknown-none-elf',
         '--message-format=json-render-diagnostics']


def cpu():
    r = resource.getrusage(resource.RUSAGE_CHILDREN)
    return r.ru_utime + r.ru_stime


def measure(command):
    start = time.perf_counter()
    subprocess.run(command, cwd=project, env=env, stdout=subprocess.DEVNULL,
                   stderr=subprocess.PIPE, check=True)
    return (time.perf_counter() - start) * 1000


def report(label, values, cost):
    print(f'{label}: median={statistics.median(values):.1f}ms '
          f'p95={sorted(values)[18]:.1f}ms cpu={cost/len(values)*1000:.1f}ms/run')


with tempfile.TemporaryDirectory() as root:
    project = Path(root) / 'dashboard'
    env = dict(os.environ, CARGO_NET_OFFLINE='true', CARGO_TARGET_DIR=root+'/target',
               SOURCE_DATE_EPOCH='1700000000')
    subprocess.run([mio, 'new', project, '--ui'], check=True)
    source = project / 'src/main.rs'
    original = source.read_text()
    print('cold ms', round(measure(cmd)))
    for name, command in [('help', [mio, '--help']), ('cargo', cargo), ('mio', cmd)]:
        start_cpu = cpu()
        report(name, [measure(command) for _ in range(20)], cpu() - start_cpu)
    for case in ['edit', 'hit', 'miss']:
        start_cpu = cpu()
        waits = []
        for n in range(20):
            text = original.replace('Progress:', f'{case}{n}:')
            source.write_text(text)
            if case != 'edit':
                measure(cmd)  # optimistic case: prebuild finished during user think time
            if case == 'miss':
                source.write_text(text.replace('miss', 'redo'))
            waits.append(measure(cmd))
        report(case, waits, cpu() - start_cpu)

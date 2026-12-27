from pathlib import Path
from tempfile import TemporaryDirectory
import runpy

api = runpy.run_path(str(Path(__file__).resolve().parents[1]/'tools/video_policy.py'))
snapshot = api['snapshot']
with TemporaryDirectory() as t:
    p = Path(t)/'rednavi-deny'
    assert not snapshot(p, True)[-1]
    p.write_text('Another Application\n')
    original = snapshot(p, True)
    assert original[-1] and 'Another Application' not in api['header'](Path(t))
    p.write_text(' Google Chrome Helper (Aperitif) # disabled\n')
    assert snapshot(p, True) != original and not snapshot(p, True)[-1]
    assert snapshot(p, False)[-1]
    p.write_text('!Google Chrome Helper (GPU)\n')
    assert not snapshot(p, False)[-1] and not snapshot(p, True)[-1]
    link = Path(t)/'rednavi-on'
    link.symlink_to(p)
    try:
        snapshot(link, False)
    except ValueError:
        pass
    else:
        raise AssertionError('refuse control symlinks')
print('Chrome video configuration checks passed')

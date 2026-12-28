from pathlib import Path
from tempfile import TemporaryDirectory
import runpy
import os

api = runpy.run_path(str(Path(__file__).resolve().parents[1]/'tools/video_policy.py'))
snapshot = api['snapshot']
with TemporaryDirectory() as t:
    p = Path(t)/'rednavi-deny'
    assert not snapshot(p, True)[-1]
    p.write_text('Another Application\n')
    original = snapshot(p, True)
    assert original[:2] == (p.parent.lstat().st_ino, p.lstat().st_ino)
    assert original[-1] and 'Another Application' not in api['header'](Path(t))
    p.write_text(' Google Chrome Helper (Aperitif) # disabled\n')
    assert snapshot(p, True) != original and not snapshot(p, True)[-1]
    assert snapshot(p, False)[-1]
    p.write_text('!Google Chrome Helper (GPU)\n')
    assert not snapshot(p, False)[-1] and not snapshot(p, True)[-1]
    assert 'RN_ICON' not in api['header'](Path(t))
    p.write_text('!iconservicesagent # keep software renderer\n')
    assert not snapshot(p, False, {'iconservicesagent'})[-1] and snapshot(p, True)[-1]
    if os.getuid() >= 501 and os.getuid() == os.geteuid():
        config = api['header'](Path(t), os.getuid())
        assert 'RN_ICON_DENY' in config and 'iconservicesagent' not in config
    for uid in (0, os.getuid()+1):
        try:
            api['header'](Path(t), uid)
        except ValueError:
            pass
        else:
            raise AssertionError('refuse system and other users')
    assert 'RN_M2V_SIM_UID' not in api['header'](Path(t))
    if os.getuid() >= 501 and os.getuid() == os.geteuid():
        for name in ('Simulator', 'SimMetalHost', 'SimRenderServer',
                     'com.apple.CoreSimulator.CoreSimulatorService'):
            p.write_text(name+'\n')
            config = api['header'](Path(t), sim_uid=os.getuid())
            deny = next(s for s in config.splitlines() if 'RN_SIM_DENY' in s)
            assert deny.endswith(', 0ULL }') and name not in config
        assert 'RN_M2V_SIM_UID' in config and 'RN_ICON' not in config
        on = Path(t)/'rednavi-on'
        on.write_text('!com.apple.CoreSimulator.CoreSimulatorService\n')
        config = api['header'](Path(t), sim_uid=os.getuid())
        assert next(s for s in config.splitlines() if 'RN_SIM_ON' in s).endswith(', 0ULL }')
        on.unlink()
    for uid in (0, os.getuid()+1):
        try:
            api['header'](Path(t), sim_uid=uid)
        except ValueError:
            pass
        else:
            raise AssertionError('refuse system and other Simulator users')
    link = Path(t)/'rednavi-on'
    link.symlink_to(p)
    try:
        snapshot(link, False)
    except ValueError:
        pass
    else:
        raise AssertionError('refuse control symlinks')
print('Chrome video configuration checks passed')

#!/usr/bin/env python3
"""Run after cargo build/test. All Heptabase calls use the local mock CLI."""
import errno, fcntl, json, os, pathlib, pty, select, shutil, struct, tempfile, termios, time
repo = pathlib.Path(__file__).resolve().parents[2]
root = pathlib.Path(tempfile.mkdtemp(prefix='kobo-tui-completion-'))
program = root / 'heptabase'
shutil.copyfile(repo / 'tests/support/heptabase_mock.py', program)
program.chmod(0o700)
env = os.environ.copy()
env.update(KOBO_APP_DIR=str(root / 'app'), HEPTABASE_CLI=str(program))
binary = os.environ.get('KOBO_TEST_BINARY', str(repo / 'target/debug/kobo-heptabase'))
fixture = str(repo / 'tests/fixtures/tui')
class Session:
    def __init__(self):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0))
            os.chdir(root)
            os.execve(binary, [binary, 'tui', '--snapshot', fixture], env)
        self.output = b''
        self.wait('書目 2 本')
    def send(self, data):
        os.write(self.fd, data)
    def wait(self, text):
        target = text.encode()
        deadline = time.monotonic() + 12
        while target not in self.output:
            if time.monotonic() > deadline:
                raise AssertionError('Timeout waiting for ' + text)
            if select.select([self.fd], [], [], 0.2)[0]:
                chunk = os.read(self.fd, 65536)
                if not chunk:
                    raise AssertionError('TUI ended early')
                self.output += chunk
        self.output = b''
    def exit(self):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([self.fd], [], [], 0.2)[0]:
                try:
                    chunk = os.read(self.fd, 65536)
                    if not chunk: break
                except OSError as error:
                    if error.errno == errno.EIO: break
                    raise
        else:
            os.kill(self.pid, 15)
            raise AssertionError('TUI did not exit')
        _, status = os.waitpid(self.pid, 0)
        os.close(self.fd)
        assert os.waitstatus_to_exitcode(status) == 0
s = Session()
s.send(b'\r\r')
s.wait('Markdown 匯出完成')
s.send(b'\r')
s.exit()
files = root / 'app/data/books/sample-book'
assert [p.name for p in files.glob('*.md')] == ['highlights.md']
s = Session()
s.send(b'\r\r')
s.wait('Markdown 匯出完成')
s.send(b'b')
s.wait('書目 2 本')
s.send(b'q')
s.exit()
assert len(list(files.glob('*.md'))) == 2
s = Session()
s.send(b'\r\x1b[B\r')
s.wait('預覽完成；按 Y')
assert not (root / 'remote.json').exists()
s.send(b'n')
s.wait('已取消；未寫入 Heptabase')
s.send(b'\r')
s.wait('預覽完成；按 Y')
s.send(b'y')
s.wait('Heptabase 寫入完成')
s.send(b'\r')
s.exit()
remote = json.loads((root / 'remote.json').read_text())
assert remote['creates'] == remote['saves'] == 1
s = Session()
s.send(b'\r\x1b[B\r')
s.wait('Heptabase 檢查完成')
s.send(b'\r')
s.exit()
assert json.loads((root / 'remote.json').read_text())['saves'] == 1
print('PTY passed: export completion, Enter exits without re-export, B returns, preview cancellation, confirmed write, unchanged skip.')
print('Isolated artifacts:', root)

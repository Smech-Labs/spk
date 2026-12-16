import hashlib, io, os, pathlib, pty, subprocess, sys, tarfile, tempfile, unittest

BIN = pathlib.Path(sys.argv.pop(1)).resolve()

def archive(items, mode):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode=mode) as tar:
        for name, data in items.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()

class Transactions(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = pathlib.Path(tmp.name)
        self.repo, self.root, self.cache = [base / n for n in ('repo', 'root', 'cache')]
        for directory in (self.repo, self.root): directory.mkdir()
        conf = base / 'repo.yaml'
        conf.write_text(f'repos:\n  - name: fixture\n    url: {self.repo.as_uri()}\n    priority: 1\n')
        self.env = dict(os.environ, SPK_ROOT=str(self.root), SPK_REPO_CONF=str(conf), SPK_STATE_DIR=str(base/'state'), SPK_CACHE_DIR=str(self.cache), TERM='xterm')
        self.index = self.repo/'index.meta'
        for name in ('common', 'a', 'b', 'c'):
            self.package(name, '1', '' if name == 'common' else 'common')

    def package(self, name, version, deps='', conflicts=''):
        control = f'name: {name}\nversion: {version}\narchitecture: x86_64\ndepends: {deps}\nconflicts: {conflicts}\n'
        payload = archive({f'usr/share/{name}': version.encode()}, 'w:xz')
        data = archive({'control.tar.xz': archive({'control': control.encode()}, 'w:xz'), 'data.tar.xz':payload}, 'w:')
        (self.repo/f'{name}.spkg').write_bytes(data)
        digest=hashlib.sha256(data).hexdigest()
        with self.index.open('a') as f:
            f.write(control+f'sha256: {digest}\nsize: {len(data)}\ninstalled-size: 1\n\n')

    def run_spk(self, *args, reply=None):
        if reply is None:
            return subprocess.run([BIN, *args], env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=15)
        master, slave = pty.openpty()
        from select import select
        from time import monotonic
        import errno
        try:
            with subprocess.Popen([BIN, *args], env=self.env, stdin=slave, stdout=slave, stderr=slave) as proc:
                os.close(slave); slave=-1
                out=b''; replied=False; deadline=monotonic()+15
                try:
                    while monotonic()<deadline:
                        if not select([master],[],[],0.25)[0]: continue
                        try: chunk=os.read(master,65536)
                        except OSError as e:
                            if e.errno == errno.EIO: break
                            raise
                        if not chunk: break
                        out+=chunk
                        if b'Continue? [y/N]' in out and not replied: os.write(master, reply); replied=True
                    return subprocess.CompletedProcess(args,proc.wait(timeout=1),out.decode(errors='replace'),'')
                finally:
                    if proc.poll() is None: proc.kill()
        finally:
            os.close(master)
            if slave >= 0: os.close(slave)

    def test_directory_keeps_index_and_downloads_in_channel(self):
        channel = self.repo / 'spk' / 'rc4'
        channel.mkdir(parents=True)
        for path in self.repo.iterdir():
            if path.is_file(): path.rename(channel / path.name)
        (self.repo / 'index.meta').write_text('name: unrelated\nversion: 9\n')
        (self.repo / 'a.spkg').write_bytes(b'wrong channel')
        with pathlib.Path(self.env['SPK_REPO_CONF']).open('a') as f:
            f.write('    directory: spk/rc4\n')
        result = self.run_spk('install', 'a', '-y')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((self.root / 'usr/share/a').read_bytes(), b'1')
        self.assertEqual((self.root / 'usr/share/common').read_bytes(), b'1')

    def test_invalid_directory_does_not_fall_back_to_repo_root(self):
        with pathlib.Path(self.env['SPK_REPO_CONF']).open('a') as f:
            f.write('    directory: ../rc4\n')
        result = self.run_spk('install', 'a', '-y')
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.root / 'usr/share/a').exists())

    def test_default_no_preserves_target_and_cache(self):
        result=self.run_spk('install','a',reply=b'\n')
        self.assertEqual(result.returncode,0,result.stdout)
        self.assertEqual(result.stdout.count('Continue? [y/N]'),1)
        self.assertEqual(list(self.root.iterdir()),[])
        self.assertFalse(self.cache.exists())

    def test_corruption_leaves_no_installation(self):
        (self.repo/'c.spkg').write_bytes(b'bad package bytes')
        result=self.run_spk('install','a','b','c','-y')
        self.assertNotEqual(result.returncode,0,result.stdout)
        self.assertIn('checksum',result.stdout+result.stderr)
        self.assertNotIn('Installing:',result.stdout)
        self.assertEqual(list(self.root.iterdir()),[])

    def test_one_plan_prompt_and_install_bar(self):
        result=self.run_spk('install','a','b','c','a',reply=b'y\n')
        self.assertEqual(result.returncode,0,result.stdout)
        for token in ('Plan:', 'Continue? [y/N]', 'Installing: [', 'Downloading: ['):
            if token.endswith('['): self.assertIn(token,result.stdout)
            else: self.assertEqual(result.stdout.count(token),1,result.stdout)
        self.assertIn('(4/4)',result.stdout)
        self.assertNotIn('(5/',result.stdout)
        for p in ('a','b','c','common'): self.assertTrue((self.root/'usr/share'/p).is_file(),p)

    def test_reports_all_unknown_before_download(self):
        result=self.run_spk('install','missing-a','a','missing-b','-y')
        self.assertNotEqual(result.returncode,0,result.stdout)
        self.assertIn('Unknown packages:',result.stdout+result.stderr)
        for name in ('missing-a','missing-b'): self.assertIn(name,result.stdout+result.stderr)
        self.assertFalse(self.cache.exists())
        self.assertEqual(list(self.root.iterdir()),[])

    def test_noninteractive_requires_yes(self):
        result=self.run_spk('install','a')
        self.assertNotEqual(result.returncode,0,result.stdout)
        self.assertIn('--yes',result.stdout+result.stderr)
        self.assertFalse(self.cache.exists())

    def test_upgrade_plans_once_and_updates_both(self):
        self.assertEqual(self.run_spk('install','a','b','-y').returncode,0)
        for p in ('a','b'): self.package(p,'2','common')
        result=self.run_spk('system-upgrade',reply=b'y\n')
        self.assertEqual(result.returncode,0,result.stdout)
        self.assertEqual(result.stdout.count('Continue? [y/N]'),1,result.stdout)
        for p in ('a','b'): self.assertEqual((self.root/'usr/share'/p).read_text(),'2',result.stdout)

    def test_failed_upgrade_keeps_old_versions(self):
        self.assertEqual(self.run_spk('install','a','b','-y').returncode,0)
        for p in ('a','b'): self.package(p,'2','common')
        (self.repo/'b.spkg').write_bytes(b'bad')
        result=self.run_spk('system-upgrade','--yes')
        self.assertNotEqual(result.returncode,0,result.stdout+result.stderr)
        self.assertIn('checksum',result.stderr)
        self.assertNotIn('Installing:',result.stdout)
        for p in ('a','b'): self.assertEqual((self.root/'usr/share'/p).read_text(),'1')

    def test_batch_remove_respects_final_dependencies_and_prompts_once(self):
        self.assertEqual(self.run_spk('install','a','b','-y').returncode,0)
        blocked=self.run_spk('remove','common','a','-y')
        self.assertNotEqual(blocked.returncode,0)
        self.assertIn('b still requires common',blocked.stderr)
        declined=self.run_spk('remove','a','b','common',reply=b'\n')
        self.assertEqual(declined.stdout.count('Continue? [y/N]'),1,declined.stdout)
        for p in ('a','b','common'): self.assertTrue((self.root/'usr/share'/p).exists())
        accepted=self.run_spk('remove','a','b','common','a',reply=b'y\n')
        self.assertEqual(accepted.returncode,0,accepted.stdout)
        self.assertEqual(accepted.stdout.count('Continue? [y/N]'),1)
        for p in ('a','b','common'): self.assertFalse((self.root/'usr/share'/p).exists())

    def test_reports_both_sides_of_conflict(self):
        self.package('conflict-a','1',conflicts='conflict-b')
        self.package('conflict-b','1')
        result=self.run_spk('install','conflict-a','conflict-b','-y')
        self.assertNotEqual(result.returncode,0)
        self.assertIn('conflict-a',result.stderr)
        self.assertIn('conflict-b',result.stderr)
        self.assertFalse(self.cache.exists())

    def test_http_resume_and_parallel_download(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        from threading import Barrier, Thread
        inputs={p.name:p.read_bytes() for p in self.repo.iterdir()}
        seen=[]
        parallel=Barrier(2,timeout=6)
        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*_): pass
            def do_GET(self):
                name=self.path.removeprefix('/')
                body=inputs.get(name)
                if body is None:
                    self.send_error(404); return
                if name in ('a.spkg','b.spkg'): parallel.wait()
                pos=0
                request_range=self.headers.get('Range')
                seen.append((name,request_range))
                if request_range:
                    pos=int(request_range.split('=')[1].rstrip('-'))
                    self.send_response(206)
                    self.send_header('Content-Range',f'bytes {pos}-{len(body)-1}/{len(body)}')
                else: self.send_response(200)
                self.send_header('Content-Length',str(len(body)-pos))
                self.end_headers(); self.wfile.write(body[pos:])
        with ThreadingHTTPServer(('127.0.0.1',0),Handler) as server:
            conf=pathlib.Path(self.env['SPK_REPO_CONF'])
            conf.write_text(f'repos:\n  - name: fixture\n    url: http://127.0.0.1:{server.server_port}\n    priority: 1\n')
            worker=Thread(target=server.serve_forever,daemon=True); worker.start()
            self.cache.mkdir(mode=0o700)
            data=inputs['a.spkg']; checksum=hashlib.sha256(data).hexdigest()
            (self.cache/f'{checksum}.part').write_bytes(data[:512])
            try: result=self.run_spk('install','a','b','-y')
            finally: server.shutdown(); worker.join(timeout=2)
        self.assertEqual(result.returncode,0,result.stdout+result.stderr)
        self.assertIn(('a.spkg','bytes=512-'),seen)
        self.assertTrue((self.cache/f'{checksum}.spkg').exists())

    def test_missing_index_checksum_is_not_an_unsigned_fallback(self):
        self.index.write_text('\n'.join(line for line in self.index.read_text().split('\n') if not line.startswith('sha256:')))
        result=self.run_spk('install','a','-y')
        self.assertNotEqual(result.returncode,0)
        self.assertIn('checksum',result.stderr)
        self.assertFalse(self.cache.exists())
        self.assertEqual(list(self.root.iterdir()),[])

    def test_download_allows_literal_bracket_in_package_name(self):
        self.package('coreutils-[','9.5')
        result=self.run_spk('install','coreutils-[','-y')
        self.assertEqual(result.returncode,0,result.stdout+result.stderr)
        self.assertTrue((self.root/'usr/share'/'coreutils-[').is_file())

    def test_packagekit_protocol_can_install_without_tty(self):
        proc=subprocess.run([BIN,'packagekit-backend'],env=self.env,input='install-packages\t0\ta;1;x86_64;fixture\nquit\n',capture_output=True,text=True,timeout=15)
        self.assertEqual(proc.returncode,0,proc.stdout+proc.stderr)
        self.assertIn('package\tinstalled\t',proc.stdout)
        self.assertNotIn('Plan:',proc.stdout)
        self.assertNotIn('Continue?',proc.stdout)
        self.assertTrue((self.root/'usr/share'/'a').is_file())

if __name__ == '__main__': unittest.main()

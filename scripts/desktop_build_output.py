"""Stream desktop build commands to a task log and report progress."""
import codecs
from contextlib import contextmanager, suppress
import os
import shutil
import signal
import subprocess
import tempfile
from time import sleep

from package_progress import Progress


@contextmanager
def owned_command(args, cwd, env, log, stdout=None):
    output = log if stdout is None else stdout
    if os.name == "nt":
        if env is not None:
            raise ValueError("Windows build commands inherit the caller environment")
        from package_job import OwnedWorker
        executable = shutil.which(args[0])
        if not executable:
            raise FileNotFoundError(args[0])
        with OwnedWorker([executable, *map(str, args[1:])], cwd, output=output, error_output=log) as child:
            yield child
        return

    with subprocess.Popen(args, cwd=cwd, env=env, stdout=output, stderr=log,
                          stdin=subprocess.DEVNULL, start_new_session=True) as child:
        try:
            yield child
        except BaseException:
            with suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGKILL)
            raise


class BuildOutput:
    def __init__(self, log, verbose):
        self.log = log
        self.progress = Progress("desktop", verbose, emit=lambda line: print(line, flush=True))

    def capture(self, args, *, cwd, stage, env=None):
        # The source build reports JSON on stdout. Keep diagnostics on stderr
        # visible during the build and record stdout separately before parsing.
        with tempfile.TemporaryFile() as stdout:
            try:
                self.run(args, cwd=cwd, stage=stage, env=env, stdout=stdout)
            finally:
                stdout.seek(0)
                report = stdout.read().decode("utf-8", errors="replace")
                self.log.write(report)
                self.log.flush()
                self.progress.feed(report)
        return report

    def run(self, args, *, cwd, stage, env=None, stdout=None):
        self.progress.set_stage(stage)
        print(f"$ {subprocess.list2cmdline([str(arg) for arg in args])}", file=self.log, flush=True)
        decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        with open(self.log.name, "rb") as reader:
            reader.seek(self.log.buffer.tell())
            with owned_command(args, cwd, env, self.log, stdout) as child:
                while True:
                    code = child.poll()
                    self.progress.feed(decoder.decode(reader.read(), final=code is not None))
                    self.progress.tick()
                    if code is not None:
                        break
                    sleep(0.1)
        if code:
            raise subprocess.CalledProcessError(code, args)

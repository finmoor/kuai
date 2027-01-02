"""安卓版的界面自动化测试：在模拟器上装好 Kuai，照人的样子点一遍主要流程。

    python android/e2e/run.py [过滤词…] [选项]

电脑这边全是隔离的：一个临时主目录里的 kuaid（调试版，自带替身 Claude Code、Codex，不联网、不花额度）、一个只听
127.0.0.1 的假 sshd。手机这边是 `src/androidTest` 里的测试（UiAutomator，从应用外面按看得见的字和无障碍名字找
元素），所以调试版、混淆过的发布版都能测。测试要电脑做的事（新建会话、断网、读记录）经一个小的 HTTP 口子叫过来，
见 [`ACTIONS`]。

要先有：开着的模拟器（能 `adb root` 的镜像，如 google_apis；带 `-gpu host`，软件渲染会让模拟器退出）、编好的
`target/debug/kuaid`、安卓调试包；`pip install paramiko`。没编的加 `--build`。

结果和失败时的截图、界面树、logcat 在 `target/android-e2e/`。
"""
import argparse
import http.server
import json
import os
import platform
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import zipfile
import zlib
from pathlib import Path

sys.stdout.reconfigure(encoding='utf-8')
ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / 'target' / 'android-e2e'
HOME, BIN, FAKE, CODE, OUT = (WORK / name for name in ('home', '9.9.9-e2e', 'fake', 'code', 'out'))  # 目录名像版本号的 kuaid 才肯连别的主机
OTHER = WORK / 'other'  # 另一台主机：登录写 ops@server，见 kuaid 的 native/fake.rs
EXE = '.exe' if os.name == 'nt' else ''
APP, TEST = 'io.github.finmoor.kuai', 'io.github.finmoor.kuai.e2e.test'
APKS = ROOT / 'android'
QUIET = {'creationflags': 0x08000000} if os.name == 'nt' else {}  # 不闪控制台窗口

parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument('only', nargs='*', help='只跑名字里有这些字的测试')
parser.add_argument('--apk', help='要测的 Kuai 安装包，默认是编出来的调试包')
parser.add_argument('--kuaid', default=str(ROOT / 'target' / 'debug' / f'kuaid{EXE}'), help='调试版的 kuaid')
parser.add_argument('--serial', help='设备，默认是唯一连着的那个')
parser.add_argument('--build', action='store_true', help='先编安装包和测试包')
parser.add_argument('--shots', action='store_true', help='过了的也留最后一张截图')
parser.add_argument('--slow', type=int, default=1, metavar='倍数', help='机器慢时每处多等几倍')
parser.add_argument('--hold', action='store_true', help='跑完不收拾，等回车：手动看看')
ARGS = parser.parse_args()


def sdk():
    for path in (os.environ.get('ANDROID_HOME'), os.environ.get('ANDROID_SDK_ROOT'),
                 os.path.join(os.environ.get('LOCALAPPDATA', ''), 'Android', 'Sdk'), os.path.expanduser('~/Android/Sdk')):
        if path and os.path.isdir(path):
            return Path(path)
    sys.exit('没找到 Android SDK：设 ANDROID_HOME')


ADB = str(sdk() / 'platform-tools' / f'adb{EXE}')


def run(*args, check=True, wait=60, **more):
    done = subprocess.run([str(one) for one in args], stdin=subprocess.DEVNULL, capture_output=True, timeout=wait, **QUIET, **more)
    text = done.stdout.decode('utf-8', 'replace')
    if check and done.returncode:
        raise RuntimeError(f'{args[0]} {" ".join(map(str, args[1:]))[:200]}：{text}{done.stderr.decode("utf-8", "replace")}'.strip())
    return text


def adb(*args, **more):
    return run(ADB, '-s', SERIAL, *args, **more)


def shell(line, **more):
    return adb('shell', line, **more)


# ---------- 电脑这边 ----------

def clean_env():
    """自己在 Kuai、Claude Code 里跑着时带着的那些不能传下去；kuaid 找到的 AI 程序都是空的。"""
    env = {key: value for key, value in os.environ.items()
           if not re.match(r'(CLAUDE|ANTHROPIC|AI_AGENT|KUAI|FR_|CODEX)', key)}
    absent = WORK / 'absent'
    absent.mkdir(parents=True, exist_ok=True)
    for name in ('claude', 'codex', 'opencode', 'agy', 'pi'):
        if os.name == 'nt':
            (absent / f'{name}.cmd').write_text('@exit /b 9009\r\n')
        else:
            (absent / name).write_text('#!/bin/sh\nexit 127\n')
            (absent / name).chmod(0o755)
    path = str(absent) + os.pathsep + env.get('PATH', '')
    env.update({
        'KUAI_LANG': 'zh-CN', 'FR_KUAID_HOME': str(HOME), 'FR_SETTINGS': str(HOME / 'settings.json'), 'FR_TEST_HOME': str(HOME),
        'FR_TEST_PATH': path, 'PATH': path, 'FR_TEST_NO_BUILTIN': '*', 'FR_SECRETS_PREFIX': 'kuai-android-test:',
        'FR_KUAID_AUTOSTART_KEY': r'Software\Kuai-test\android\KuaidRun' if os.name == 'nt' else str(WORK / 'autostart.desktop'),
        'GIT_CONFIG_GLOBAL': str(WORK / 'gitconfig'), 'USERPROFILE': str(HOME), 'HOME': str(HOME),
        'CLAUDE_CONFIG_DIR': str(FAKE / 'config'), 'KUAI_PLUGIN_SOURCE': str(WORK / 'store'),
        # 电脑和手机不在一个时区
        'FR_KUAID_ZONE': 'America/Los_Angeles',
    })
    if os.name == 'nt':
        env['FR_TEST_SHELL'] = os.environ.get('COMSPEC', 'cmd.exe')
    env.update({'FR_TEST_SSH': str(WORK / f'ssh{EXE}'), 'FR_TEST_KUAID': KUAID})
    return env


def kuai(*args, wait=60, home=None):
    env = dict(ENV, FR_KUAID_HOME=str(home)) if home else ENV
    done = subprocess.run([KUAID, *args], stdin=subprocess.DEVNULL, capture_output=True, timeout=wait, env=env, cwd=CODE, **QUIET)
    return {'code': done.returncode, 'out': done.stdout.decode('utf-8', 'replace'), 'err': done.stderr.decode('utf-8', 'replace')}


def git(repo, *args):
    run('git', '-C', repo, '-c', 'user.name=Tester', '-c', 'user.email=tester@example.com', *args, env=ENV)


def make_repo(name):
    repo = CODE / name
    repo.mkdir(parents=True)
    git(repo, 'init', '-q', '-b', 'main')
    (repo / 'README.md').write_text(f'# {name}\n\n第一段说明。\n', encoding='utf-8', newline='\n')
    (repo / 'src').mkdir()
    (repo / 'src' / 'main.py').write_text('print("hello")\n' * 40, encoding='utf-8', newline='\n')
    git(repo, 'add', '-A')
    git(repo, 'commit', '-q', '-m', '初始提交')
    return repo


def png(width, height, color):
    part = lambda kind, data: struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    return (b'\x89PNG\r\n\x1a\n' + part(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
            + part(b'IDAT', zlib.compress((b'\0' + bytes(color) * width) * height)) + part(b'IEND', b''))


def packed(path, files):
    """Office 文件：几份 XML 打成一个 zip。"""
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as pack:
        for name, text in files.items():
            pack.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + text)


def pdf(pages):
    """几页的 PDF，每页一行字。"""
    kids = ' '.join(f'{4 + at * 2} 0 R' for at in range(len(pages)))
    objects = ['<< /Type /Catalog /Pages 2 0 R >>', f'<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>',
               '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>']
    for at, text in enumerate(pages):
        draw = f'BT /F1 40 Tf 60 700 Td ({text}) Tj ET'
        objects += [f'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {5 + at * 2} 0 R >>',
                    f'<< /Length {len(draw)} >>\nstream\n{draw}\nendstream']
    out, places = '%PDF-1.4\n', []
    for at, body in enumerate(objects, 1):
        places.append(len(out))
        out += f'{at} 0 obj\n{body}\nendobj\n'
    rows = ''.join(f'{place:010d} 00000 n \n' for place in places)
    return (f'{out}xref\n0 {len(places) + 1}\n0000000000 65535 f \n{rows}'
            f'trailer\n<< /Size {len(places) + 1} /Root 1 0 R >>\nstartxref\n{len(out)}\n%%EOF\n').encode()


def make_docs(repo):
    """看文件的用例要的：Markdown、图片、PDF、Excel、Word 各一份。"""
    docs = repo / 'docs'
    docs.mkdir()
    parts = ['---', 'title: 手册', '---', '', '# 手册', '']
    for at in range(1, 13):
        parts += [f'## 第 {at} 节', '', f'第 {at} 节的内容。\n\n' * 8]
    (docs / 'guide.md').write_text('\n'.join(parts), encoding='utf-8', newline='\n')
    (docs / 'wide.png').write_bytes(png(240, 80, (60, 110, 200)))
    (docs / 'paper.pdf').write_bytes(pdf(['Page one', 'Page two', 'Page three']))
    office = 'http://schemas.openxmlformats.org'
    parts = f'{office}/package/2006/relationships'
    kinds = f'{office}/officeDocument/2006/relationships'
    types = f'<Types xmlns="{office}/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>'

    def rels(kind, target):
        return f'<Relationships xmlns="{parts}"><Relationship Id="rId1" Type="{kinds}/{kind}" Target="{target}"/></Relationships>'
    cells = f'{office}/spreadsheetml/2006/main'
    packed(docs / 'budget.xlsx', {
        '[Content_Types].xml': types,
        '_rels/.rels': rels('officeDocument', 'xl/workbook.xml'),
        'xl/workbook.xml': f'<workbook xmlns="{cells}" xmlns:r="{kinds}"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>',
        'xl/_rels/workbook.xml.rels': rels('worksheet', 'worksheets/sheet1.xml'),
        'xl/styles.xml': f'''<styleSheet xmlns="{cells}"><numFmts count="1"><numFmt numFmtId="170" formatCode="#,##0.00"/></numFmts>
<fonts count="2"><font><sz val="11"/></font><font><b/><sz val="11"/><color rgb="FFFFFFFF"/></font></fonts>
<fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
<fill><patternFill patternType="solid"><fgColor rgb="FF6648D4"/></patternFill></fill></fills>
<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="3"><xf/>
<xf fontId="1" fillId="2" applyFont="1" applyFill="1"/><xf numFmtId="170" applyNumberFormat="1"/></cellXfs></styleSheet>''',
        'xl/worksheets/sheet1.xml': f'''<worksheet xmlns="{cells}"><cols><col min="1" max="1" width="24" customWidth="1"/></cols><sheetData>
<row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" s="1" t="inlineStr"><is><t>Amount</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>Server room</t></is></c><c r="B2" s="2"><v>1280000</v></c></row></sheetData></worksheet>''',
    })
    words = f'{office}/wordprocessingml/2006/main'
    head = '<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>{}</w:t></w:r></w:p>'
    body = ''.join(head.format(f'Part {at}') + '<w:p><w:r><w:t>Some words. </w:t></w:r></w:p>' * 30 for at in range(1, 5))
    packed(docs / 'report.docx', {
        '[Content_Types].xml': types,
        '_rels/.rels': rels('officeDocument', 'word/document.xml'),
        'word/styles.xml': f'<w:styles xmlns:w="{words}"><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style></w:styles>',
        'word/document.xml': f'<w:document xmlns:w="{words}"><w:body>{body}</w:body></w:document>',
    })
    git(repo, 'add', '-A')
    git(repo, 'commit', '-q', '-m', '看文件用的')


def make_store():
    """顶替官方的插件源：三个装上就有的插件，头两个有配图。"""
    store = WORK / 'store'
    for name in ('blue', 'green', 'plain'):
        at = store / 'plugins' / name
        at.mkdir(parents=True)
        (at / 'plugin.toml').write_text(f"""protocol = 4
name = "{name}"
version = "1.0.0"
about = "测试插件 {name}"
run = ["node", "main.js"]

[[notify]]
id = "{name}"
name = "{name}"
""", encoding='utf-8', newline='\n')
        (at / 'main.js').write_text('process.stdin.resume();\n')
        (at / 'README.md').write_text(f'# {name}\n\n{name} 的说明。\n', encoding='utf-8', newline='\n')
    for name, color in (('blue', (60, 110, 200)), ('green', (60, 150, 90))):
        at = store / 'shots' / name
        at.mkdir(parents=True)
        (at / 'one.png').write_bytes(png(640, 400, color))
        (at / 'two.png').write_bytes(png(400, 640, color))
        (at / 'shots.toml').write_text(f"""[[shot]]
file = "one.png"
text = "{name} 的第一张"
size = [640, 400]

[[shot]]
file = "two.png"
text = "{name} 的第二张"
size = [400, 640]
""", encoding='utf-8', newline='\n')
    git(store, 'init', '-q', '-b', 'main')
    git(store, 'add', '-A')
    git(store, 'commit', '-q', '-m', 'Add plugins')


def make_skill(folder, name):
    at = folder / name
    at.mkdir(parents=True)
    (at / 'SKILL.md').write_text(f'---\nname: {name}\ndescription: {name} 的说明\n---\n\n{name} 的正文。\n', encoding='utf-8', newline='\n')


def make_kit():
    """电脑上的一个文件夹，里面两个技能：当来源用。"""
    for name in ('tidy-notes', 'draw-chart'):
        make_skill(WORK / 'kit' / 'skills', name)


TIDIER = '''"""替身 Claude Code 的一次性问答，照旁边的 tidy.json：先写出 part 这一段，等有了 answer 再答。"""
import json, pathlib, sys, time
sys.stdin.buffer.read()
file = pathlib.Path(__file__).with_name('tidy.json')


def say(one):
    print(json.dumps(one), flush=True)


told = False
while True:
    try:
        mode = json.loads(file.read_text(encoding='utf-8'))
    except (OSError, ValueError):  # 正写着
        mode = {}
    if 'answer' in mode:
        say({'type': 'result', 'subtype': 'success', 'is_error': False, 'result': mode['answer']})
        break
    if 'part' in mode and not told:
        told = True
        say({'type': 'stream_event', 'event': {'type': 'content_block_delta', 'delta': {'type': 'text_delta', 'text': mode['part']}}})
    time.sleep(0.1)
'''


def make_tidier():
    """整理记忆用的程序。平时不列：要用的测试自己列出来、选上它。"""
    script = FAKE / 'tidier.py'
    script.write_text(TIDIER, encoding='utf-8', newline='\n')
    command = FAKE / ('tidier.cmd' if os.name == 'nt' else 'tidier')
    if os.name == 'nt':
        command.write_text(f'@"{sys.executable}" "{script}"\r\n')
    else:
        command.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{script}"\n')
        command.chmod(0o755)
    preset = kuai('preset', 'add', '--name', '替身整理', '--program', 'claude', '--command', command.as_posix())
    if preset['code']:
        sys.exit(f'加不了预设：{preset}')


class Line:
    """手机连过来的那条线：假 sshd。断开就是结束它。"""

    def __init__(self):
        with socket.socket() as one:
            one.bind(('127.0.0.1', 0))
            self.port = one.getsockname()[1]
        self.proc = None

    def up(self):
        if self.proc:
            return
        log = open(OUT / 'sshd.log', 'ab')
        self.proc = subprocess.Popen(
            [sys.executable, '-u', ROOT / 'tools' / 'ui-test' / 'fake-sshd.py', HOME, KUAID, str(self.port), '--ed25519', '--daemon'],
            stdout=log, stderr=log, env=dict(ENV, PYTHONUTF8='1'), **QUIET)
        (WORK / 'sshd.pid').write_text(str(self.proc.pid))
        until(lambda: port_open(self.port), 20, '假 sshd 没起来')

    def down(self):
        if self.proc:
            self.proc.terminate()
            self.proc.wait(10)
            (WORK / 'sshd.pid').unlink(missing_ok=True)
            self.proc = None


def port_open(port):
    with socket.socket() as one:
        one.settimeout(0.5)
        return one.connect_ex(('127.0.0.1', port)) == 0


def until(ready, secs, what):
    end = time.time() + secs
    while not ready():
        if time.time() > end:
            raise RuntimeError(what)
        time.sleep(0.2)


def leftover():
    """上一次被掐断的：它的常驻进程、假 sshd 还在。"""
    global ENV
    if not Path(KUAID).exists():
        return
    ENV = clean_env()
    kuai('daemon', 'stop', '--yes')
    kuai('daemon', 'stop', '--yes', home=OTHER)
    pid = WORK / 'sshd.pid'
    if pid.exists():
        try:
            os.kill(int(pid.read_text()), signal.SIGTERM)
        except OSError:
            pass


def wipe():
    """清掉上一次的。git 的对象是只读的，Windows 上要先放开；刚结束的程序还占着时等一等。"""
    def free(act, path, _):
        os.chmod(path, 0o700)
        act(path)

    for left in range(20, -1, -1):
        try:
            if WORK.exists():
                shutil.rmtree(WORK, onexc=free)
            return
        except OSError:
            if not left:
                raise
            time.sleep(0.5)


def start_host():
    global KUAID, ENV, LINE
    KUAID = str(BIN / f'kuaid{EXE}')
    leftover()
    wipe()
    for one in (HOME, OTHER, BIN, FAKE / 'config', CODE, OUT):
        one.mkdir(parents=True)
    ENV = clean_env()
    shutil.copy(ARGS.kuaid, KUAID)
    vendor = ROOT / 'vendor' / 'conpty' / 'x64'
    if os.name == 'nt' and vendor.is_dir():
        shutil.copytree(vendor, BIN, dirs_exist_ok=True)
    claude = FAKE / f'claude{EXE}'
    shutil.copy(ARGS.kuaid, claude)
    (FAKE / 'settings.json').write_text(json.dumps({'env': {'CLAUDE_CONFIG_DIR': str(FAKE / 'config')}}), encoding='utf-8')
    make_docs(make_repo('shop'))
    make_repo('tools')
    # 有远端的，在两台主机上算同一个项目
    git(make_repo('wiki'), 'remote', 'add', 'origin', 'https://git.example.com/team/wiki.git')
    make_store()
    make_kit()
    LINE = Line()
    shutil.copy(ARGS.kuaid, WORK / f'ssh{EXE}')
    (WORK / 'ssh.daemons').write_text(f'ops@server={OTHER}', encoding='utf-8')
    kuai('daemon', 'start', home=OTHER)
    kuai('api', 'state.apply', '{"ops":[{"op":"set_label","label":"study"}]}', home=OTHER)
    said = kuai('daemon', 'start')
    if said['code']:
        sys.exit(f'kuaid 没起来：{said}')
    preset = kuai('preset', 'add', '--name', '替身', '--program', 'claude', '--command', f'{claude} fake-claude --settings {FAKE / "settings.json"}')
    if preset['code']:
        sys.exit(f'加不了预设：{preset}')
    codex = FAKE / f'codex{EXE}'
    shutil.copy(ARGS.kuaid, codex)
    (FAKE / 'codex-home').mkdir()
    preset = kuai('preset', 'add', '--name', '替身 Codex', '--program', 'codex', '--home', str(FAKE / 'codex-home'), '--command', f'{codex} fake-threads')
    if preset['code']:
        sys.exit(f'加不了预设：{preset}')
    make_tidier()
    # 手机上新建会话默认用列着的头一个：别的都不列
    kuai('preset', 'default', '替身')
    for one in json.loads(kuai('preset', 'list', '--json')['out'])['items']:
        if one['name'] != '替身':
            kuai('preset', 'set', one['id'], '--hosts', 'none')
    LINE.up()


def stop_host():
    LINE.down()
    kuai('daemon', 'stop', '--yes')
    kuai('daemon', 'stop', '--yes', home=OTHER)


# ---------- 给手机上的测试叫的 ----------

def fresh(**_):
    """每条测试开始前：会话都结束，应用清空重来，只连着这台电脑。"""
    LINE.up()
    shell(f'am force-stop {APP}; rm -f /sdcard/Pictures/e2e-* /sdcard/Download/e2e-*')
    git(CODE / 'shop', 'checkout', '-q', '--', '.')
    (FAKE / 'config' / 'acts.log').unlink(missing_ok=True)
    listed = json.loads(kuai('session', 'list', '--json')['out'] or '{}').get('items', [])
    for one in listed:
        kuai('session', 'close', one['term'], '--yes')
    for one in ('blue', 'green', 'plain'):
        kuai('plugin', 'remove', one, '--yes')
    for one in json.loads(kuai('archive', 'list', '--json')['out'] or '{}').get('items', []):
        kuai('archive', 'delete', one['id'], '--yes')
    for one in json.loads(kuai('api', 'state.get', '{}')['out']).get('servers', []):
        kuai('api', 'state.apply', json.dumps({'ops': [{'op': 'remove_server', 'id': one['id']}]}))
    # 权限、通知、语言跟着一起清掉；界面固定用中文找字
    shell(f'pm clear {APP}; cmd locale set-app-locales {APP} --user 0 --locales zh-CN')
    key = (Path(str(HOME) + '.host_key_ed25519.pub')).read_text().split()
    hub = {'hub': {'name': '测试电脑', 'address': '10.0.2.2', 'port': LINE.port, 'user': 'tester', 'host_key': ' '.join(key[:2])}}
    local = WORK / 'hosts.json'
    local.write_text(json.dumps(hub, ensure_ascii=False), encoding='utf-8')
    files = f'/data/data/{APP}/files'
    adb('push', local, '/data/local/tmp/hosts.json')
    owner = shell(f'stat -c %u /data/data/{APP}').strip()
    shell(f'mkdir -p {files} && cp /data/local/tmp/hosts.json {files}/hosts.json && chown -R {owner}:{owner} {files} && chmod 600 {files}/hosts.json && restorecon -R {files}')
    return {}


def line(up, **_):
    LINE.up() if up else LINE.down()
    return {}


def study(up, **_):
    """另一台主机关机、开机。"""
    deny = WORK / 'ssh.deny'
    if up:
        deny.unlink(missing_ok=True)
        kuai('daemon', 'start', home=OTHER)
        # 刚失败过的隔一阵才再去连，不等它
        kuai('sync', 'now')
    else:
        deny.touch()
        kuai('daemon', 'stop', '--yes', home=OTHER)
    return {}


def do_kuai(args, other=False, **_):
    return kuai(*args, home=OTHER if other else None)


def read(path, **_):
    """`code/…`、`home/…`、`fake/…` 下的一个文件；没有的是空的。"""
    one = WORK / path
    return {'out': one.read_text(encoding='utf-8', errors='replace') if one.is_file() else ''}


def place(path, **_):
    """临时目录里的 `path` 在电脑上的完整路径。"""
    return {'out': (WORK / path).as_posix()}


OWN = (FAKE / 'config' / 'skills', OTHER / '.claude' / 'skills')  # Claude Code 自己的技能目录：电脑、另一台主机


def own_skill(name, other=False, **_):
    """替身 Claude Code 自己的技能目录里放一个。"""
    make_skill(OWN[other], name)
    return {}


def bare(**_):
    """记忆关掉，自己加的来源、技能都去掉。"""
    def api(method, ask=None):
        said = kuai('api', method, json.dumps(ask or {}))
        return json.loads(said['out']) if said['code'] == 0 and said['out'].strip() else None

    api('memory.switch', {'on': False, 'range': 'all', 'list': []})
    for one in api('source.list') or []:
        if not one.get('builtin') and one['kind'] != 'plugin':
            api('source.remove', {'url': one['url'], 'skills': True})
    names = [one['skill']['name'] for one in (api('skills.list') or {}).get('skills', [])]
    names = [name for name in names if name != 'kuai']
    if names:
        api('skills.remove', {'names': names})
    for name in ('shop', 'tools', 'wiki'):
        kuai('repo', 'remove', name, '--yes')
    for skills in OWN:
        if skills.exists():
            shutil.rmtree(skills)
    return {}


def pixels(path, **_):
    """`code/…` 下的一张 PNG 多宽多高。"""
    return dict(zip(('width', 'height'), struct.unpack('>II', (WORK / path).read_bytes()[16:24])))


def write(path, text, **_):
    one = WORK / path
    one.parent.mkdir(parents=True, exist_ok=True)
    one.write_text(text, encoding='utf-8', newline='\n')
    return {}


def said(term, **_):
    """替身 Claude Code 收到过的话，一行一条（换行写成 ⏎）。"""
    shown = kuai('session', 'show', term, '--json')
    where = json.loads(shown['out']) if shown['code'] == 0 else {}
    lines = []
    for file in (FAKE / 'config' / 'projects').rglob('*.jsonl'):
        if where.get('talk', {}).get('session', '') not in str(file) or 'subagents' in file.parts:
            continue
        for text in file.read_text(encoding='utf-8').splitlines():
            one = json.loads(text)
            if one.get('type') != 'user':
                continue
            content = one['message']['content']
            parts = [content] if isinstance(content, str) else [part.get('text') or f'<{part["type"]}>' for part in content]
            lines.append(' '.join(parts).replace('\n', '⏎'))
    return {'out': '\n'.join(lines)}


def side(term, name, **_):
    """派出去的子任务 `name` 的记录原文。"""
    return {'out': '\n'.join(file.read_text(encoding='utf-8') for file in (FAKE / 'config' / 'projects').rglob(f'agent-{name}.jsonl'))}


def photo(name, **_):
    """相册里放一张 64×64 的图。"""
    (WORK / name).write_bytes(png(64, 64, (200, 90, 144)))
    put(WORK / name, f'/sdcard/Pictures/{name}')
    return {}


def push(name, text, **_):
    (WORK / name).write_text(text, encoding='utf-8')
    put(WORK / name, f'/sdcard/Download/{name}')
    return {}


def unpush(name, **_):
    """下载目录里的那个文件删掉。"""
    shell(f'rm -f /sdcard/Download/{name}; content call --uri content://media --method scan_file --arg /sdcard/Download/{name}', check=False)
    return {}


def put(local, there):
    adb('push', local, there)
    shell(f'content call --uri content://media --method scan_file --arg {there}', check=False)


def name(**_):
    """这台电脑在手机上的名字。"""
    return {'out': platform.node()}


def stop_app(**_):
    """像系统缺内存时那样：不经过应用，直接结束它的进程。"""
    shell(f'kill -9 $(pidof {APP})', check=False)
    until(lambda: not shell(f'pidof {APP}', check=False).strip(), 10, '应用没结束')
    # 系统过一会儿才当它没了：马上又打开的话，会被算在没了的那个头上
    until(lambda: f':{APP}/' not in shell('dumpsys activity lru', check=False), 30, '系统没发现应用结束了')
    time.sleep(1)
    return {}


ACTIONS = {'fresh': fresh, 'line': line, 'study': study, 'kuai': do_kuai, 'read': read, 'write': write, 'pixels': pixels, 'said': said, 'side': side,
           'place': place, 'own_skill': own_skill, 'bare': bare, 'photo': photo, 'push': push, 'unpush': unpush, 'stop_app': stop_app, 'name': name}


class Bridge(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        ask = json.loads(self.rfile.read(int(self.headers['Content-Length'])).decode('utf-8'))
        try:
            said, code = ACTIONS[ask.pop('do')](**ask), 200
        except Exception as err:  # 手机上的测试照这句话报
            said, code = {'error': f'{type(err).__name__}: {err}'}, 500
        body = json.dumps(said, ensure_ascii=False).encode('utf-8')
        self.send_response(code)
        self.send_header('Content-Type', 'application/json; charset=utf-8')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


# ---------- 手机这边 ----------

def pick_device():
    if ARGS.serial:
        return ARGS.serial
    listed = [line.split('\t')[0] for line in run(ADB, 'devices').splitlines()[1:] if line.endswith('\tdevice')]
    # 同一个模拟器经 `adb connect` 又连了一次的，只算一个
    local = [one for one in listed if one.startswith('emulator-')] or listed
    if len(local) != 1:
        sys.exit(f'连着 {len(local)} 台设备：{local}。开一台模拟器，或用 --serial 指定')
    return local[0]


def build():
    gradle = APKS / ('gradlew.bat' if os.name == 'nt' else 'gradlew')
    done = subprocess.run([str(gradle), ':app:assembleDebug', ':e2e:assembleDebugAndroidTest', '-Pkuai.abis=x86_64', '--console=plain', '-q'], cwd=APKS)
    if done.returncode:
        sys.exit('没编过')


def install(package, path):
    """这台设备上装着的就是它时不重装。"""
    path = Path(path)
    if not path.is_file():
        sys.exit(f'没有 {path}：先加 --build')
    stamp = f'{path.name} {path.stat().st_size} {int(path.stat().st_mtime)}'
    mark = f'/data/local/tmp/kuai-e2e-{package}'
    if shell(f'cat {mark} 2>/dev/null', check=False).strip() == stamp:
        return
    try:
        adb('install', '-r', '-d', '-t', path, wait=300)
    except RuntimeError as err:
        if 'INSTALL_FAILED_UPDATE_INCOMPATIBLE' not in str(err):
            raise
        # 签名不同（换测发布版和调试版）
        adb('uninstall', package)
        adb('install', '-t', path, wait=300)
    shell(f"echo '{stamp}' > {mark}")


def prepare_device():
    global SERIAL
    SERIAL = pick_device()
    if shell('id -u').strip() != '0':
        adb('root')
        time.sleep(1)
        adb('wait-for-device')
    if shell('id -u').strip() != '0':
        sys.exit('要能 adb root 的模拟器镜像（google_apis，不是 google_apis_playstore）')
    install(APP, ARGS.apk or APKS / 'app/build/outputs/apk/debug/app-debug.apk')
    install(TEST, APKS / 'e2e/build/outputs/apk/androidTest/debug/e2e-debug-androidTest.apk')
    # 先编译好：adb 装的没编译过，每次打开都现场校验，机器慢时十几秒打不开，被系统当成没响应结束掉
    shell(f'cmd package compile -m speed -f {APP}', check=False)
    # 动画关掉，点了就到
    for name in ('window_animation_scale', 'transition_animation_scale', 'animator_duration_scale'):
        shell(f'settings put global {name} 0')
    shell('settings put system font_scale 1.0; settings put system accelerometer_rotation 0; settings put system user_rotation 0')
    shell(f'rm -rf /sdcard/Android/data/{TEST}/files/shots; input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard')
    adb('logcat', '-c', check=False)


def run_tests(port):
    """跑，一条一行地报；返回没过的。"""
    asks = ['-e', 'bridge', f'10.0.2.2:{port}']
    if ARGS.shots:
        asks += ['-e', 'shots', 'all']
    if ARGS.slow > 1:
        asks += ['-e', 'slow', str(ARGS.slow)]
    if ARGS.only:
        asks += ['-e', 'tests_regex', "'.*(" + '|'.join(re.escape(one) for one in ARGS.only) + ").*'"]
    proc = subprocess.Popen([ADB, '-s', SERIAL, 'shell', 'am', 'instrument', '-w', '-r', *asks, f'{TEST}/androidx.test.runner.AndroidJUnitRunner'],
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **QUIET)
    fields, key, bad, count, since, total = {}, None, [], 0, time.time(), 0
    raw = open(OUT / 'instrument.log', 'w', encoding='utf-8')
    for line in proc.stdout:
        line = line.decode('utf-8', 'replace').rstrip('\r\n')
        raw.write(line + '\n')
        raw.flush()
        if line.startswith('INSTRUMENTATION_STATUS: '):
            key, _, value = line[len('INSTRUMENTATION_STATUS: '):].partition('=')
            fields[key] = value
        elif line.startswith('INSTRUMENTATION_STATUS_CODE: '):
            code, name, stack = int(line.split()[-1]), fields.get('test', ''), fields.get('stack', '')
            total = int(fields.get('numtests') or total)
            fields, key = {}, None
            if code == 1:
                since = time.time()
                continue
            if code in (-3, -4):
                continue
            count += 1
            print(f'{"过" if code == 0 else "挂"} {name}（{time.time() - since:.1f} 秒）', flush=True)
            if code != 0:
                bad.append(name)
                print('   ', '\n    '.join(stack.splitlines()[:6]), flush=True)
        elif line.startswith('INSTRUMENTATION_'):
            key = None
            if 'shortMsg' in line or 'Error' in line or 'FAILED' in line:
                bad.append(line)
                print(line, flush=True)
        elif key:
            fields[key] += '\n' + line
    proc.wait()
    if not count and not bad:
        bad.append('一条也没跑')
    # 设备断了、测试进程被结束了：没跑完的不能当过了
    if count < total:
        bad.append(f'中途断了：{total} 条只跑完 {count} 条')
        print(bad[-1], flush=True)
    print(f'共 {count} 条，挂 {len(bad)} 条')
    return bad


def main():
    if ARGS.build:
        build()
    prepare_device()
    start_host()
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Bridge)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    start, bad = time.time(), ['没跑完']
    try:
        bad = run_tests(server.server_address[1])
        print(f'用了 {time.time() - start:.0f} 秒')
    finally:
        (OUT / 'logcat.txt').write_text(adb('logcat', '-d', '-v', 'time', check=False), encoding='utf-8')
        adb('pull', f'/sdcard/Android/data/{TEST}/files/shots', OUT, check=False)
        (OUT / 'kuaid.log').write_text(kuai('log', '-n', '400')['out'], encoding='utf-8')
        if bad:
            print(f'截图、界面树、日志在 {OUT}')
        if ARGS.hold:
            input('回车收拾')
        stop_host()
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()

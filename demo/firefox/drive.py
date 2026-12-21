"""Drives a Firefox started with --marionette, through its protocol: starts
its profiler, opens a page, and after some seconds saves the profile and
quits. Saving the profile needs MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1."""
import json, socket, sys, time
url, out, wait = sys.argv[1], sys.argv[2], float(sys.argv[3])
for _ in range(150):
    try:
        sock = socket.create_connection(("127.0.0.1", 2828)); break
    except OSError:
        time.sleep(0.2)
file = sock.makefile("rb")
ids = iter(range(1, 1000))
def receive():
    size = b""
    while (c := file.read(1)) != b":":
        size += c
    return json.loads(file.read(int(size)))
def send(name, params={}):
    body = json.dumps([0, next(ids), name, params]).encode()
    sock.sendall(str(len(body)).encode() + b":" + body)
    reply = receive()
    if reply[2]:
        sys.exit(f"{name}: {reply[2]}")
    return reply[3]
receive()
send("WebDriver:NewSession", {"capabilities": {"pageLoadStrategy": "none"}})
time.sleep(3)
send("Marionette:SetContext", {"value": "chrome"})
send("WebDriver:ExecuteScript", {"script": """
  Services.profiler.StartProfiler(64 * 1024 * 1024, 1,
    ["js", "stackwalk", "screenshots", "ipcmessages", "processcpu", "memory", "jssources"],
    ["GeckoMain", "Compositor", "Renderer", "DOM Worker", "StyleThread"]);
""", "args": []})
time.sleep(0.5)
send("Marionette:SetContext", {"value": "content"})
send("WebDriver:Navigate", {"url": url})
time.sleep(wait)
send("Marionette:SetContext", {"value": "chrome"})
send("WebDriver:ExecuteAsyncScript", {"script": """
  const [path, done] = arguments;
  Services.profiler.dumpProfileToFileAsync(path).then(() => done(true), e => done(String(e)));
""", "args": [out], "scriptTimeout": 120000})
send("Marionette:Quit", {"flags": ["eAttemptQuit"]})

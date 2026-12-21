"""Serves the Firefox Profiler's examples at /examples/, and the page that
clicks their buttons at /."""
import http.server, os, sys
examples, www, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
class Handler(http.server.SimpleHTTPRequestHandler):
    def translate_path(self, path):
        path = path.split("?")[0]
        if path.startswith("/examples/"):
            return os.path.join(examples, path[len("/examples/"):])
        return os.path.join(www, path.lstrip("/"))
    def log_message(self, *args):
        pass
http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()

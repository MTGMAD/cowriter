"""A stand-in for a model server: always suggests the same words."""
import json, http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n=int(self.headers['Content-Length']); body=json.loads(self.rfile.read(n))
        out=json.dumps({"response":" world, how are you today","done":True}).encode()
        self.send_response(200); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(out))); self.end_headers(); self.wfile.write(out)
    def log_message(self,*a): pass
http.server.HTTPServer(('127.0.0.1',11434),H).serve_forever()

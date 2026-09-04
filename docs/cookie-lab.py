#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
cookie-lab.py — 쿠키 동작 원리 실습 서버 (의존성 없음, Python 표준 라이브러리만 사용)

실행:  python3 cookie-lab.py
접속:  http://localhost:8000
       (개발자 도구의 Network 탭과 Application > Cookies 탭을 함께 열어 둘 것)

관찰 포인트:
  ① [로그인] 클릭 → Network 탭에서 POST /login 응답의 Set-Cookie 헤더 3개 확인
  ② Application > Cookies 에 3개가 저장됨 (session_token / theme / temp)
  ③ [서버 상태 조회] 클릭 → 요청의 Cookie 헤더에 3개가 자동 첨부됨 (코드는 아무것도 안 함)
  ④ 화면 비교: 서버는 3개를 받지만, document.cookie(JS)에는 theme·temp만 보임
     → session_token은 HttpOnly라서 JS에 보이지 않음 (XSS 방어의 실체)
  ⑤ [로그아웃] 클릭 → Set-Cookie: session_token=; Max-Age=0 → 저장소에서 즉시 사라짐
  ⑥ 브라우저를 완전히 종료 후 재접속 → temp(세션 쿠키)는 사라지고 theme(Max-Age)은 생존
"""
import http.server
import json
import secrets
import urllib.parse

PORT = 8000

PAGE = """<!DOCTYPE html>
<html lang="ko"><head><meta charset="utf-8"><title>cookie-lab</title>
<style>
 body{font-family:sans-serif;max-width:760px;margin:2rem auto;line-height:1.6}
 button{margin:0 6px 6px 0;padding:8px 14px;font-size:14px;cursor:pointer}
 pre{background:#f3f4f6;padding:12px;border-radius:8px;white-space:pre-wrap;word-break:break-all}
 .box{border:1px solid #cbd5e1;border-radius:10px;padding:12px 16px;margin:12px 0}
 h3{margin:4px 0 8px} .hint{color:#64748b;font-size:13px}
</style></head><body>
<h2>cookie-lab — 쿠키 동작 원리 실습</h2>
<p class="hint">개발자 도구의 <b>Network</b> 탭(Set-Cookie/Cookie 헤더)과
<b>Application &gt; Cookies</b>(저장소)를 함께 열어 두고 버튼을 눌러 보세요.</p>

<button onclick="login()">① 로그인 (쿠키 3개 발급)</button>
<button onclick="whoami()">② 서버 상태 조회 (자동 첨부 확인)</button>
<button onclick="logout()">③ 로그아웃 (session_token 삭제)</button>
<button onclick="render()">④ 화면 갱신</button>

<div class="box"><h3>서버가 이번 요청에서 받은 Cookie 헤더</h3>
<pre id="server">아직 조회 전 — ② 버튼을 누르세요</pre></div>

<div class="box"><h3>JS가 보는 document.cookie (HttpOnly는 여기 안 보임!)</h3>
<pre id="js"></pre></div>

<div class="box"><h3>설명</h3>
<ul>
 <li><b>session_token</b> — HttpOnly + Max-Age=600. 서버 화면에는 보이지만
     JS 화면에는 절대 나타나지 않는다 → XSS가 성공해도 못 훔치는 이유.</li>
 <li><b>theme</b> — HttpOnly 없음 + Max-Age=3600. JS로 읽고 쓸 수 있는 설정 쿠키.
     브라우저를 껐다 켜도 살아 있다(persistent).</li>
 <li><b>temp</b> — Max-Age 없음 = 세션 쿠키. 브라우저 완전 종료 시 소멸.</li>
</ul></div>

<script>
async function login(){ await fetch('/login', {method:'POST'}); await whoami(); }
async function logout(){ await fetch('/logout', {method:'POST'}); await whoami(); }
async function whoami(){
  const r = await fetch('/whoami');          // 같은 출처 → 쿠키 자동 첨부 (옵션 불필요)
  const d = await r.json();
  document.getElementById('server').textContent =
    d.cookie_header || '(Cookie 헤더 없음 — 아무 쿠키도 첨부되지 않음)';
  render();
}
function render(){
  document.getElementById('js').textContent =
    document.cookie || '(document.cookie 비어 있음)';
}
render();
</script></body></html>"""


class Handler(http.server.BaseHTTPRequestHandler):
    def _html(self, body):
        data = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _json(self, obj, cookies=()):
        data = json.dumps(obj, ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        for c in cookies:                       # Set-Cookie는 쿠키당 한 줄씩
            self.send_header("Set-Cookie", c)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path = urllib.parse.urlparse(self.path).path
        if path == "/":
            self._html(PAGE)
        elif path == "/whoami":
            # 서버가 아는 것은 "이번 요청에 실려온 Cookie 헤더"가 전부다
            self._json({"cookie_header": self.headers.get("Cookie", "")})
        else:
            self.send_error(404)

    def do_POST(self):
        path = urllib.parse.urlparse(self.path).path
        if path == "/login":
            token = secrets.token_urlsafe(24)   # 실제 서비스라면 서버가 해시를 저장할 것
            self._json({"ok": True}, cookies=[
                # ① 인증 쿠키: HttpOnly — JS에서 절대 보이지 않는다
                f"session_token={token}; HttpOnly; Path=/; Max-Age=600; SameSite=Lax",
                # ② 설정 쿠키: JS로 읽기 가능, 1시간 persistent
                "theme=dark; Path=/; Max-Age=3600; SameSite=Lax",
                # ③ 세션 쿠키: Max-Age 없음 → 브라우저 완전 종료 시 소멸
                "temp=1; Path=/; SameSite=Lax",
            ])
        elif path == "/logout":
            # '삭제'의 실체 = 같은 식별자(이름·Path)로 Max-Age=0 덮어쓰기 지시
            self._json({"ok": True}, cookies=[
                "session_token=; Path=/; Max-Age=0",
            ])
        else:
            self.send_error(404)

    def log_message(self, fmt, *args):
        # 터미널에서도 왕복을 관찰할 수 있게 Cookie 헤더를 함께 출력
        print(f"{self.command} {self.path}  |  Cookie: {self.headers.get('Cookie', '(없음)')}")


if __name__ == "__main__":
    print(f"cookie-lab: http://localhost:{PORT}  (중지: Ctrl+C)")
    http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()

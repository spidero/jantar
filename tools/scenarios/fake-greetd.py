#!/usr/bin/env python3
"""A stand-in for greetd: takes the login screen's messages on a socket and answers as greetd
does. ala's password is "jantar-test-pass"; ola also needs the code 123; guest needs nothing.

fake-greetd.py SOCKET LOG   (LOG gets one line for each message, without the passwords)
"""
import json
import os
import socket
import struct
import sys
import time

path, log = sys.argv[1], open(sys.argv[2], "a", buffering=1)
server = socket.socket(socket.AF_UNIX)
server.bind(path)
server.listen(4)
SUCCESS = {"type": "success"}
REFUSED = {"type": "error", "error_type": "auth_error", "description": "pam_authenticate: AUTH_ERR"}


def ask(kind, text):
    return {"type": "auth_message", "auth_message_type": kind, "auth_message": text}


def handle(state, m):
    kind = m["type"]
    if kind == "create_session":
        if state.get("user"):
            return {"type": "error", "error_type": "error", "description": "a session is already being configured"}
        state.update(user=m["username"], step="password")
        return SUCCESS if m["username"] == "guest" else ask("secret", "Password: ")
    if kind == "post_auth_message_response":
        answer = m.get("response")
        if state["step"] == "password":
            time.sleep(0.3)
            if answer != "jantar-test-pass":
                return REFUSED
            if state["user"] == "ola":
                state["step"] = "code"
                return ask("visible", "Verification code:")
            return SUCCESS
        return SUCCESS if answer == "123" else REFUSED
    if kind == "cancel_session":
        state.clear()
        return SUCCESS
    if kind == "start_session":
        state.clear()
        return SUCCESS
    return {"type": "error", "error_type": "error", "description": "unknown message"}


state = {}
while True:
    conn, _ = server.accept()
    while True:
        head = conn.recv(4, socket.MSG_WAITALL)
        if len(head) < 4:
            break
        m = json.loads(conn.recv(struct.unpack("=I", head)[0], socket.MSG_WAITALL))
        shown = {k: ("***" if k == "response" else v) for k, v in m.items()}
        answer = handle(state, m)
        log.write(json.dumps(shown) + " -> " + answer["type"] + "\n")
        data = json.dumps(answer).encode()
        conn.sendall(struct.pack("=I", len(data)) + data)
    conn.close()

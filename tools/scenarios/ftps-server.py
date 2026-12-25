#!/usr/bin/env python3
"""An FTPS server for amber's scenarios: TLS asked for after connecting (AUTH TLS, as
ftps:// and ftpes:// expect) and required for logins and data, one user, a self-signed
certificate.

    tools/scenarios/ftps-server.py ROOT PORT USER PASSWORD CERT KEY

Needs pyftpdlib with pyOpenSSL (python3-pyftpdlib, python3-openssl). Its log goes to
stderr.
"""

import logging
import sys

from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import TLS_FTPHandler
from pyftpdlib.servers import FTPServer


def main():
    root, port, user, password, cert, key = sys.argv[1:7]
    users = DummyAuthorizer()
    users.add_user(user, password, root, perm="elradfmwMT")
    handler = TLS_FTPHandler
    handler.authorizer = users
    handler.certfile = cert
    handler.keyfile = key
    handler.tls_control_required = True
    handler.tls_data_required = True
    logging.basicConfig(level=logging.INFO, stream=sys.stderr)
    FTPServer(("127.0.0.1", int(port)), handler).serve_forever()


if __name__ == "__main__":
    main()

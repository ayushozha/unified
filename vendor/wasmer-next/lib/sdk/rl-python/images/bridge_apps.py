"""Real endpoints shared by the in-guest and native HTTP measurements."""

from fastapi import FastAPI, Request, Response
from flask import Flask, request

fast = FastAPI()
flask = Flask(__name__, static_folder=None, root_path="/")


@fast.post("/echo")
async def fast_echo(request: Request):
    return Response(await request.body(), status_code=201, media_type="application/octet-stream")


@flask.post("/echo")
def flask_echo():
    return flask.response_class(request.get_data(), status=201, mimetype="application/octet-stream")

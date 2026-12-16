"""Send requests to a local ASGI application without a listener."""

import asyncio
import json
import sys

import httpx
from fastapi import FastAPI
from fastapi.exceptions import RequestValidationError
from pydantic import BaseModel, ConfigDict, Field, ValidationError
from starlette.applications import Starlette
from starlette.responses import JSONResponse
from starlette.routing import Route


class Batch(BaseModel):
    model_config = ConfigDict(strict=True, extra="forbid")
    label: str = Field(min_length=1, max_length=128)
    values: list[int] = Field(min_length=1, max_length=256)


async def invalid(request, error):
    return JSONResponse({"error": "invalid batch"}, status_code=422)


fast = FastAPI(exception_handlers={RequestValidationError: invalid})


@fast.post("/total")
async def total(batch: Batch):
    return {"label": batch.label, "total": sum(batch.values)}


async def handle(request):
    batch = Batch.model_validate_json(await request.body())
    return JSONResponse(await total(batch))


star = Starlette(
    routes=[Route("/total", handle, methods=["POST"])],
    exception_handlers={ValidationError: invalid},
)


def client(app):
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://guest", trust_env=False)


async def main():
    async with client(fast) as session:
        response = await session.post(
            "/total", content=sys.stdin.buffer.read(), headers={"content-type": "application/json"}
        )
        print(json.dumps([response.status_code, response.json()]))


if __name__ == "__main__":
    asyncio.run(main())

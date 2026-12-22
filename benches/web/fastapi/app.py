from typing import Annotated

from fastapi import FastAPI
from fastapi.responses import PlainTextResponse
from pydantic import BaseModel, EmailStr, Field

app = FastAPI()


class Message(BaseModel):
    message: str


class Item(BaseModel):
    sku: Annotated[str, Field(min_length=1, max_length=20)]
    quantity: Annotated[int, Field(ge=1, le=100)]
    price_cents: Annotated[int, Field(ge=1)]


class Order(BaseModel):
    email: EmailStr
    note: Annotated[str | None, Field(max_length=200)] = None
    items: Annotated[list[Item], Field(min_length=1, max_length=50)]


class Receipt(BaseModel):
    user_id: int
    lines: int
    total_cents: int


@app.get("/api/plaintext", response_class=PlainTextResponse)
async def plaintext() -> str:
    return "Hello, World!"


@app.get("/api/json")
async def json() -> Message:
    return Message(message="Hello, World!")


@app.post("/api/users/{user_id}/orders")
async def order(user_id: int, order: Order) -> Receipt:
    total = sum(i.quantity * i.price_cents for i in order.items)
    return Receipt(user_id=user_id, lines=len(order.items), total_cents=total)

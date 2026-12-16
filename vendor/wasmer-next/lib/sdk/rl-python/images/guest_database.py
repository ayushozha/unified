"""SQLAlchemy 2.x example for an isolated WASIX workspace, run by guest Python."""

import json
import sys

from sqlalchemy import create_engine, select
from sqlalchemy.orm import DeclarativeBase, Mapped, Session, mapped_column


class Base(DeclarativeBase):
    pass


class Observation(Base):
    __tablename__ = "observations"

    id: Mapped[int] = mapped_column(primary_key=True)
    value: Mapped[str]


def open_database():
    # Use modern SQLite transactions, including for SELECT, DDL and savepoints.
    return create_engine(
        "sqlite+pysqlite:////workspace/observations.db",
        connect_args={"autocommit": False},
    )


def append_and_read(rows):
    """Commit one entire batch or leave existing observations intact."""
    if not isinstance(rows, list) or any(
        not isinstance(row, dict)
        or set(row) != {"id", "value"}
        or type(row["id"]) is not int
        or not isinstance(row["value"], str)
        for row in rows
    ):
        raise ValueError("expected integer id and text value")
    engine = open_database()
    try:
        Base.metadata.create_all(engine)
        with Session(engine) as session, session.begin():
            session.add_all(Observation(**row) for row in rows)
            records = session.scalars(select(Observation).order_by(Observation.id))
            return [{"id": item.id, "value": item.value} for item in records]
    finally:
        engine.dispose()


if __name__ == "__main__":
    print(json.dumps(append_and_read(json.load(sys.stdin))))

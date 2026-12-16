# LNG-05 · SQLAlchemy transactions inside a private WASIX workspace

For synchronous SQLAlchemy with SQLite, use the pinned Python 3.13.20 package and its checked Bash and coreutils dependencies. The older runtime remains available to its existing math image. The newer package was tested using exact hashes. The database file is private to the current sandbox.

[Measured results](../../records/LNG-05/02-experiment-and-benchmark.json). Both paths inserted, read and committed all 129 expected bound values in the same order.

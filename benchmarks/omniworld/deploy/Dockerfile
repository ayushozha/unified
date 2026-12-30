FROM scratch
ARG WORKER_ID=65532
COPY --chown=${WORKER_ID}:${WORKER_ID} wasmer8-omniworld /wasmer8-omniworld
COPY --chown=${WORKER_ID}:${WORKER_ID} fixtures /fixtures
USER ${WORKER_ID}:${WORKER_ID}
ENTRYPOINT ["/wasmer8-omniworld", "--chronolab"]

# Supply a locally available Python image as PYTHON_IMAGE.
ARG PYTHON_IMAGE
FROM ${PYTHON_IMAGE}
COPY --chmod=0555 reference_adapter.py /h10-adapter
ENTRYPOINT ["/h10-adapter"]

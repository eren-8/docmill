FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p docmill && mkdir /cache

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/docmill /docmill
COPY --from=build --chown=nonroot:nonroot /cache /cache
ENV DOCMILL_LISTEN=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/docmill"]
CMD ["serve"]

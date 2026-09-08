# ===== Stage 1: builder - Rust 툴체인으로 컴파일 =====
FROM rust:1-bookworm AS builder
WORKDIR /app

# 소스 전체 복사 (target/ 등은 .dockerignore로 제외 됨 - STEP 3.1b)
COPY . .

# release 바이너리 빌드 (서버만; seed는 필요시 --bin seed 추가)
# RUN cargo build --release --bin linenb-backend
RUN cargo build --release --bin linenb-backend --bin seed --bin expire

# ===== Stage 2: runtime - 바이너리만 담은 슬림 이미지 =====
FROM debian:bookworm-slim
WORKDIR /app

# builder에서 검파일된 바이너리만 가져온다
COPY --from=builder /app/target/release/linenb-backend /usr/local/bin/linenb-backend
# (추가)
COPY --from=builder /app/target/release/seed /usr/local/bin/seed
COPY --from=builder /app/target/release/expire /usr/local/bin/expire

EXPOSE 8080
CMD ["linenb-backend"]

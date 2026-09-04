# ===== Stage 1: build the SPA =====
FROM node:20-bookworm AS builder
WORKDIR /app
# pnpm 버전 고정: 락파일(9.0) = 로컬 pnpm 10. corepack 기본(최신 11)은 Node22+ 요구라 충돌.
# pnpm 활성화
RUN corepack enable && corepack prepare pnpm@10.30.3 --activate
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
ARG VITE_API_BASE=/api/v1                 # 빌드 타임 주입 (상대경로)
ENV VITE_API_BASE=$VITE_API_BASE
RUN pnpm build                            # tsc -b && vite build → dist/

# ===== Stage 2: serve with nginx =====
FROM nginx:alpine
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=builder /app/dist /usr/share/nginx/html
EXPOSE 80

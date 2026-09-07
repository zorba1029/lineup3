# Phase 3 — MySQL: StatefulSet + PVC + Secret (2026-09-07)

MySQL 8.4를 StatefulSet(replicas 1) + headless Service + PVC로 올리고, 비밀번호를 Secret으로 분리하고,
Pod를 죽여도 **이름·디스크·데이터가 유지되는 것**을 Phase 2 Redis와 대비해 확인했다.
seed Job은 선행 조건(마이그레이션·seed 바이너리) 때문에 **Phase 4 끝으로 이동**.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 매니페스트 | `k8s/manifests/mysql/{service,statefulset}.yaml`, `secret.yaml`(**미커밋**), `secret.yaml.example`(커밋) |
| StorageClass | `local-path (default)` · `rancher.io/local-path` · Reclaim **Delete** · **WaitForFirstConsumer** · 확장 불가 |
| 워크로드 | StatefulSet `mysql` → Pod **`mysql-0`** (이미지 `mysql:8.4` 로컬, mysqld 8.4.8) |
| Service | `mysql` **headless**(`clusterIP: None`) → DNS `mysql`이 Pod IP 직접 반환, `mysql-0.mysql`도 가능 |
| 스토리지 | PVC `data-mysql-0`(2Gi RWO) → PV `pvc-2acca2dd-…` → 노드 `/var/lib/rancher/k3s/storage/<pv>_linenb_data-mysql-0` (LocalVolume) |
| 검증 | 일회용 Pod에서 `mysql -h mysql -ulinenb -pdev linenb` 접속 · `character_set_server=utf8mb4` · 행 삽입 → Pod 삭제 → **행 생존**, PVC AGE 연속 |

## 3-0. StorageClass

```bash
kubectl get storageclass
```

| 열 | 값 | 의미 |
|---|---|---|
| PROVISIONER | `rancher.io/local-path` | Phase 1에서 본 `local-path-provisioner` pod가 PV를 만든다 |
| RECLAIMPOLICY | `Delete` | **PVC 삭제 = PV·데이터 삭제.** StatefulSet 삭제는 PVC를 남기지만 `delete pvc`/`delete ns`는 데이터를 날림 |
| VOLUMEBINDINGMODE | `WaitForFirstConsumer` | PVC는 소비 Pod가 노드에 배정될 때까지 `Pending` (에러 아님) |
| ALLOWVOLUMEEXPANSION | `false` | 나중에 크기 못 키움 |

## 3-1. Secret

| 값 | 비밀? | 둘 곳 |
|---|---|---|
| `MYSQL_ROOT_PASSWORD`, `MYSQL_PASSWORD` | 예 | **Secret `mysql-secret`** |
| `MYSQL_DATABASE=linenb`, `MYSQL_USER=linenb` | 아니오 | StatefulSet `env[].value` 직접 |

- `stringData`에 평문을 적으면 서버가 base64로 바꿔 `data`에 저장. `type: Opaque` = 임의 키·값
- **base64 ≠ 암호화**: `kubectl get secret -o yaml` → `ZGV2` → `base64 -d` → `dev`
- **`last-applied-configuration` 어노테이션에 `stringData` 평문이 그대로 남는다.** Secret 읽기 권한 = 평문 노출.
  `kubectl apply --server-side`면 이 어노테이션이 안 생김
- **git 제외**: repo가 public. `.gitignore`에 `k8s/manifests/**/secret.yaml`. 커밋은 `secret.yaml.example`(값 `change-me`)만
- example 확장자를 `.yaml`로 두면 `kubectl apply -f <dir>/`나 Argo CD가 **같은 이름의 Secret을 `change-me`로 덮어쓴다** →
  kubectl은 `.yaml/.yml/.json`만 읽으므로 `secret.yaml.example`로 이름 변경

## 3-2. headless Service + StatefulSet

| | Deployment (Redis) | StatefulSet (MySQL) |
|---|---|---|
| Pod 이름 | 무작위 접미사 | **순번** `mysql-0`, 재생성돼도 동일 |
| 디스크 | 없음 | **Pod별 PVC** (`volumeClaimTemplates`), Pod 삭제 후에도 PVC 유지 |
| DNS | Service 이름 | Service 이름 + **Pod별** `mysql-0.mysql` (headless 필요) |
| 여러 개 | 동시 | 0,1,2… 순차 |
| 재생성 타이밍 | 옛 Pod Terminating 중 즉시 | **옛 Pod 완전 삭제 후** (이름 충돌 방지) |

```
"mysql"          ──▶ coredns ──▶ Pod IP (ready인 것들)     ← backend DATABASE_URL host
"mysql-0.mysql"  ──▶ coredns ──▶ mysql-0의 IP              ← replica 구성 시 primary 지정용
```

| 필드 | 의미 |
|---|---|
| Service `clusterIP: None` | headless. 가상 IP 없이 Pod IP를 DNS로 직접 반환 |
| `serviceName: mysql` | StatefulSet 필수. Pod별 DNS의 근거 |
| **`args:`** | **compose `command:` = Docker CMD = k8s `args`.** k8s `command`는 ENTRYPOINT라 `docker-entrypoint.sh`를 대체해 버려 DB·유저 초기화가 안 됨 |
| `env[].valueFrom.secretKeyRef` | Secret의 키 하나를 환경변수로 |
| `volumeMounts` ↔ `volumeClaimTemplates` | 이름 `data`로 연결. PVC 이름 = `data-mysql-0` |
| `accessModes: ReadWriteOnce` | 노드 하나 읽기·쓰기. 로컬 디스크는 이것만 |
| `storage: 2Gi` | 확장 불가라 처음이 상한. local-path는 실제로 크기를 강제하진 않음 |
| `storageClassName` 생략 | default = `local-path` |

**MySQL 이미지 규칙**: `MYSQL_*` 환경변수는 **데이터 디렉토리가 빈 첫 시작에만** 적용. PVC가 남아 있는 한 Secret을 바꿔도
DB 비밀번호는 안 바뀐다.

스토리지 체인:

```
StatefulSet ─volumeClaimTemplates─▶ PVC data-mysql-0 (ns linenb) ─WaitForFirstConsumer─▶ local-path-provisioner
   ─▶ PV pvc-<uid> (클러스터 전역, LocalVolume, 노드 고정) ─▶ /var/lib/rancher/k3s/storage/<pv>_linenb_data-mysql-0
   ─▶ 컨테이너 /var/lib/mysql
```

LocalVolume은 nodeAffinity로 노드에 고정 → 다중 노드에서 local-path를 쓰면 Pod가 그 노드에만 뜬다.

## 3-3. 검증

```bash
# (a) 접속: DNS·Secret 유저·DB·args 네 가지를 한 번에
kubectl run mysql-client --rm -it --restart=Never --image=mysql:8.4 -- \
  mysql -h mysql -ulinenb -pdev linenb -e "SELECT VERSION(); SHOW VARIABLES LIKE 'character_set_server'; SHOW DATABASES;"
# → 8.4.8 / utf8mb4 / information_schema, linenb, performance_schema (linenb 유저라 mysql·sys는 안 보임 — 정상)

# (b) 영속성
kubectl exec mysql-0 -- mysql -ulinenb -pdev linenb -e "CREATE TABLE persist_test(id INT, note VARCHAR(50)); INSERT INTO persist_test VALUES (1,'before pod delete');"
kubectl delete pod mysql-0 && kubectl get pods -w        # deleted → Pending → ContainerCreating → Running (1s, 초기화 생략)
kubectl exec mysql-0 -- mysql -ulinenb -pdev linenb -e "SELECT * FROM persist_test;" && kubectl get pvc   # 행 생존, PVC AGE 연속
kubectl exec mysql-0 -- mysql -ulinenb -pdev linenb -e "DROP TABLE persist_test;"   # Phase 4 마이그레이션 전 정리
```

**겪은 실수**: `--restart=Never`를 `restart=Never`로 오타 → 플래그가 아닌 **명령 인자**로 전달 →
`docker-entrypoint.sh: exec: restart=Never: not found`, 기본 `--restart=Always`라 재시작 반복(RESTARTS 6).
`--rm`은 attach 중 정상 종료해야 삭제하므로 Ctrl-C로 끊으면 Pod가 남아 다음 실행이 `AlreadyExists`.
→ `kubectl get pod` + `logs`로 상태 확인 후 `delete pod`.

## seed Job을 Phase 4로 미룬 이유

- `seed.rs`는 마이그레이션을 돌리지 않는다(`users` 테이블 전제). 마이그레이션은 backend `main.rs` 기동 시 →
  **backend가 한 번 떠야** seed 가능
- argon2 해시 → SQL만으론 불가, Rust 바이너리 필요. 그런데 `backend/Dockerfile`은 `--bin linenb-backend`만 빌드 →
  Phase 4에서 Dockerfile에 `--bin seed` 추가(배포 관심사, 앱 규칙 위반 아님)

## 다음 Phase로 넘기는 것

- **Phase 4**: backend `DATABASE_URL=mysql://linenb:<pw>@mysql:3306/linenb`(host = headless Service 이름),
  `REDIS_URL=redis://redis:6379`. Secret은 `backend-secret`(DATABASE_URL 전체 + JWT_SECRET).
  MySQL readinessProbe(compose healthcheck `mysqladmin ping` 대응)는 backend와 함께 — 없으면 backend가 MySQL 준비 전에
  붙으려다 죽는 걸 먼저 겪어 본다
- **Phase 9**: Secret은 git에 없으므로 Argo CD 동기화 대상이 아님 → 클러스터에 손으로 선주입. 한계와 대안(Sealed Secrets 등) 논의

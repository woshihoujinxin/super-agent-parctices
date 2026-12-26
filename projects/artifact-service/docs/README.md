# artifact-service

## 定位

独立的**产出物存储服务**：接收 orchestrator 上传的交付物，按 SHA-256 记录摘要，
提供元数据查询与下载。把产物存储从调度/运行时中拆出，方便以后替换为 S3/OSS 或加签名鉴权。

## 接口（默认 `http://127.0.0.1:8084`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 健康检查 |
| `POST /api/artifacts` | `ArtifactUpload{root_id?, name, media_type, content}` → `ArtifactMeta`（返回下载 `url`） |
| `GET /api/artifacts`（`?root_id=`） | 列出产物元数据 |
| `GET /api/artifacts/{id}` | 单个产物元数据 |
| `GET /api/artifacts/{id}/download` | 下载内容；中文文件名用 RFC 5987 `filename*` 处理 |

CORS 全开放（演示用）。

## 存储

- `ARTIFACT_DATA_DIR`（默认 `projects/artifact-service/artifacts/data`）：
  - `index.json`：`ArtifactMeta` 列表；
  - `files/`：按产物 id 存放的原始内容（demo worker 产出为 UTF-8 文本/Markdown/JSON）。
- `ARTIFACT_PUBLIC_URL`（默认 `http://<bind>`）：写入 `ArtifactMeta.url` 的下载前缀，远程部署时改成对外地址。

## 运行

```powershell
cargo run -p artifact-service
```

## 测试

```powershell
cargo test -p artifact-service
```

覆盖：上传、存储、列表/读取、下载 URL 编码中文文件名。

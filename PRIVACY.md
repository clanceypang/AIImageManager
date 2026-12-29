# 本地数据与隔离 · Privacy

公开版的应用标识为 `com.clanceypang.aiimagemanager.public`。首次启动不会查找旧版配置、图库或模型。程序在 Windows 的 Roaming AppData 下按应用标识建立 SQLite 索引、设置、缓存和本地模型数据，在 Local AppData 使用独立 WebView 配置。数据库、缩略图、运行记录、备份、参照、向量和错误信息可能包含可识别的个人数据，不应公开。界面模糊仅影响显示。

照片通过本机文件选择器导入或扫描。基础图库无需模型，AI 通过标准输入输出调用本地组件。应用不自动下载权重。首次安装缺少 WebView2 时安装器会联系微软。外部链接、依赖下载及用户选择的云同步目录可能产生网络流量。仅处理有权使用的图片，使用人脸识别前请确认授权和当地要求。

旧目录只读检查覆盖所选目录及其祖先的旧版管理目录，另外检查根目录的数据库及特征缓存标记。只读仍在公开版数据目录生成独立索引和缩略图。没有标记的目录可能无法识别。不要让不同版本或其他程序同时操作同一图库，不要选择含旧库的上级目录、嵌套库、链接或同步盘。需整理旧照片时请将照片复制到新的独立目录，不要复制管理目录。普通图库的移动、导入、回收、撤销和清空可能实际修改或删除文件。公开版使用独立的 `_aim_public_docs`、`_aim_public_trash` 等目录。先备份，核对选中范围再确认。

卸载前关闭程序并备份。勾选删除应用数据将清除该应用的两个配置目录，可能丢失索引、参照和历史。照片和备份应位于安装、配置目录之外。手动解压的 AI 组件、外部权重和图库内的管理目录可能留存。

The public build uses a dedicated Windows app ID, profile, local database and cache. It does not migrate settings or fetch model weights. Indexes, thumbnails, embeddings, file names and logs may be sensitive. Keep them private. The installer may download Microsoft's WebView2 runtime when absent. Use authorized images only. Marker detection is conservative and incomplete. Browse legacy folders read-only and organize a separate copy containing only images. Do not share nested, linked or concurrently managed folders between versions. Keep backups outside installation and app data directories. Uninstalling with data removal clears the public profile. External files and manually installed components may remain.

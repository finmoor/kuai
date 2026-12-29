# 配图

插件库里的卡片、介绍页上面放的截图，让人不装就看得出插件是做什么的。图放在[插件源](../README.md#插件源)仓库的 `shots/` 里，一个插件一个目录：

```
plugins/
  hello/               插件自己的目录，不放配图
shots/
  hello/               和插件的目录同名
    shots.toml         索引
    list.webp          中文界面的
    list.en.webp       英文界面的
```

不放进插件自己的目录：那里的内容一变，装着的都会提示有新版。换图、加图不影响装着的插件。

随 Kuai 提供的插件，用官方插件源里同名的那一份。只有一个插件的仓库（根上就是 `plugin.toml`）、从目录装的没有配图。

## 索引

```toml shots.toml
[[shot]]                           # 一张一节，最多 8 张。头一张是封面：卡片上用它
file = "list.webp"                 # 图的文件名，和 shots.toml 在同一个目录里
text = "合并请求列表，带检查结果"      # 一句说明，写在图下面
size = [1280, 800]                 # 图的宽、高（像素）
file_en = "list.en.webp"           # 界面不是中文时用；不写用 file
text_en = "Pull requests with their checks"
size_en = [1280, 760]              # file_en 的宽、高；不写和 size 一样

[[shot]]
file = "create.png"
text = "定时任务结束后自动创建"
text_en = "Created automatically when a scheduled task ends"
size = [1280, 800]
```

- 图没到之前，各端照 `size` 留地方；不写的，图到了版面会跳。
- 换了图不用改名：Kuai 照内容认，换了就重新取。

## 图

- PNG、JPEG、WebP。照内容认，和扩展名对不上的不显示。
- 一张 2 MB 以内，宽、高各 4096 像素以内。推荐 WebP，300 KB 以内：有人看时主机才去取，一张一张都要等。
- 卡片上缩得很小，封面只截说明用途的那一块，不要整个窗口。
- 用演示的数据拍，不要有真名、地址、令牌。

## 写错了的

图没写对的，插件照样列、照样能装，只是没有那张图：索引读不了的整个插件没有图；文件不在、种类不支持的少那一张；英文那张用不了的用中文的。指到别的目录里的（`../`）、链接都算不在。原因写在主机的日志里。

推之前核对一遍：

```sh
kuai plugin check .     # 在仓库的根上：各个插件，和 shots/ 里的索引、图
```

核对得更严：没写 `text`、`text_en`，`size` 和图对不上，图在目录里而索引没列的，都会提出来。

# 插件的代码。kuai.py 是 SDK，原样留着，不要改。
from kuai import serve, settings


def run(params):
    # 点了清单里的命令。target 是点的那个会话、文件或仓库；回 message 提示一句，回 copy 复制，回 url 打开网址
    target = params["target"]
    return {"message": f"{settings['greeting']}，{target.get('name') or target['path']}"}


serve({"command.run": run})

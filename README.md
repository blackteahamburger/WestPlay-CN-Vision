<p align="center"><img src="ui/public/westplay.png" width="112" alt="WestPlay CN Vision"></p>

<h1 align="center">WestPlay CN Vision</h1>

<p align="center">
  <b>为《欧洲卡车模拟 2》与《美国卡车模拟》打造的车机屏。</b><br>
  你的地图、你的音乐、还有开车时刷的 B 站 —— 全在你卡车自己的中控屏上。
</p>

<p align="center">
  <a href="https://github.com/LucianLuu/WestPlay-CN-Vision/releases/latest"><img alt="下载 Windows 版" src="https://img.shields.io/badge/下载-Windows%2010%20%7C%2011-3fb950?style=for-the-badge"></a>
  <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-2b2b2b?style=for-the-badge">
  <img alt="ETS2 1.62" src="https://img.shields.io/badge/ETS2-1.62-2b2b2b?style=for-the-badge">
  <img alt="ATS 1.62" src="https://img.shields.io/badge/ATS-1.62-2b2b2b?style=for-the-badge">
  <a href="LICENSE"><img alt="许可协议 GPL-3.0-or-later" src="https://img.shields.io/badge/许可协议-GPL--3.0--or--later-2b2b2b?style=for-the-badge"></a>
</p>

<p align="center">
  <a href="#特点">特点</a> ·
  <a href="#和原版有什么不同">和原版有什么不同</a> ·
  <a href="#安装">安装</a> ·
  <a href="#更新">更新</a> ·
  <a href="#致谢">致谢</a>
</p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images-cn/home-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/images-cn/home-light.png">
  <img alt="WestPlay CN Vision 的主屏幕：地图、音乐、网易云音乐、哔哩哔哩、QQ 音乐" src="docs/images-cn/home-dark.png">
</picture>

WestPlay CN Vision 为 WestPlay 提供中文界面。Spotify、YouTube、YouTube Music 与网易云音乐、哔哩哔哩、QQ 音乐都可以从车机主屏直接打开。

## 特点

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images-cn/maps-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images-cn/maps-light.png">
        <img alt="地图，街道级别" src="docs/images-cn/maps-dark.png" width="100%">
      </picture>
      <h3>来自你自己游戏的地图</h3>
      用你的游戏地图（含 ProMods 等地图 Mod）实时绘制，带你的路线、逐向导航，
      以及搜索后直接加进游戏 GPS 的途经点。
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images-cn/dashboard-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images-cn/dashboard-light.png">
        <img alt="仪表盘：地图与正在播放的音乐并排" src="docs/images-cn/dashboard-dark.png" width="100%">
      </picture>
      <h3>为驾驶而生的仪表盘</h3>
      地图与正在播放的音乐并排，车速、限速标志、休息倒计时、天气，
      一个界面里看得全。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images-cn/home-apps-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images-cn/home-apps-light.png">
        <img alt="主屏幕第二页：日历、车辆、天气、抖音、酷狗音乐、设置" src="docs/images-cn/home-apps-dark.png" width="100%">
      </picture>
      <h3>一大堆常驻应用</h3>
      日历（图标显示当天日期）、车辆状态、天气、抖音、酷狗音乐、设置…
      全部用玩家自制的 Apple 风格图标，深色浅色各一套。
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images-cn/qq-music-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images-cn/qq-music-light.png">
        <img alt="QQ 音乐" src="docs/images-cn/qq-music-dark.png" width="100%">
      </picture>
      <h3>QQ 音乐，完整版</h3>
      自绘界面 + 本地中间层取数，随安装包附带、自动启停。登录状态、个性化推荐、
      官方榜单、雷达推荐、音量记忆 —— 重启不用重新登录。
    </td>
  </tr>
</table>

## 和原版有什么不同

这一版是基于原版 WestPlay 2.4.0（GPL-3.0）由 **DeepSeek Harness** 参与，经过大量修改得到的。

### 汉化

- 主屏、设置、伴侣程序的界面全部中文化
- 游戏内 UI 文案、提示、引导流程汉化

### 音乐和视频

在伴侣程序的「账号」页登录相应服务。YouTube 和 YouTube Music 共用 YouTube 登录，Spotify 单独登录。哔哩哔哩与 YouTube 各自保留搜索记录、播放历史和音量设置。

主屏还提供 Apple Music、抖音、酷狗音乐、酷我音乐、本地播放器和电台。在线内容取决于相应服务的网络可用性和账号权限。

### 媒体控件

从仪表盘的「正在播放」卡片可以回到对应应用。播放、暂停、切歌和音量快捷键跟随当前播放器。网易云音乐和 QQ 音乐还支持显示歌词。

## 安装

1. 到 [Releases](https://github.com/LucianLuu/WestPlay-CN-Vision/releases/latest) 下载最新的安装包
2. 运行安装，按提示完成
3. 启动游戏，WestPlay 会自动连接

需要 Windows 10 / 11（64 位），游戏版本 1.62。

### QQ 音乐

QQ 音乐用的是本地中间层（随安装包附带，约 70 MB 运行时），启动 WestPlay 时会自动拉起，
关闭时自动退出，不需要你手动操作。

第一次使用时在 QQ 音乐界面的「我的」里登录，之后会一直保持。

### 手机远程车机（Mobile WebUI）

让手机和电脑连接同一个可信局域网，在 Companion 的「设置」页开启「手机远程车机」。点击显示的完整配对链接复制地址，再用手机浏览器打开。手机同步显示 WestPlay 车机画面，单指点击或拖动会操作游戏里同一个车机界面。

功能默认关闭，开关会保存。关闭后会断开手机连接并释放 TCP 8765；重新开启后请复制新的配对链接。如果端口被占用，释放端口后再关闭并重新开启。配对链接可控制车机，请勿公开分享；连接使用局域网 HTTP，不要将端口转发到公网。

## 更新

更新**从本仓库的 Releases 获取**，使用 WestPlay CN Vision 自己的签名密钥校验：

- 每次启动 30 秒后检查一次，之后每 6 小时一次
- 也可以在伴侣程序的「关于」页手动检查
- 更新包下载后会**验签**，签名不对不会安装
- 安装时游戏需要关闭

发版流程见 [RELEASE-CN-VISION.md](RELEASE-CN-VISION.md)。

## 隐私

地图、本地音乐和路线保存在你的电脑上。使用在线服务时，WestPlay 会连接相应的平台，例如 Spotify、YouTube、网易云音乐、哔哩哔哩和 QQ 音乐。各平台按各自的隐私政策处理数据。

QQ 音乐的登录会话保存在本机，WestPlay 启动播放器时会把会话交给本地的隐藏播放页面。退出登录会清除保存的会话。

## 致谢

- **[enes-less/WestPlay](https://github.com/enes-less/WestPlay)** —— 原版，一切的起点（GPL-3.0）
- **L-1124/QQMusicApi** —— QQ 音乐接口封装与中间层（GPL-3.0）
- **[@jntm-5686](https://github.com/jntm-5686) / [Westplay-improved-version](https://github.com/jntm-5686/Westplay-improved-version)** ——
  YTHQ 平板屏幕适配、中文输入法候选条、哔哩哔哩座舱客户端（三块的主要代码都来自这里）
- **@lingbz112** WestPlayCN项目提供空间音频适配
- **@GooseLLL** 提供 Apple 风格图标包
- 所有帮忙测试、报 bug 的玩家

## 许可协议

[GPL-3.0-or-later](LICENSE)，与原版一致。

本项目是原版 WestPlay 的衍生作品：所有原版的代码仍是原作者 enes-less 的版权，
本版在其基础上的修改同样以 GPL-3.0 发布。第三方组件许可见
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

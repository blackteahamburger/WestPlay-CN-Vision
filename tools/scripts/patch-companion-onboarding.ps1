<#
  预编译 3.0 companion（`ui/dist/index.html` + `assets/companion-*.js`）的新手引导与账号页修补。

  这份 companion 是 3.0 的 dist，源码不在本仓、`ui/dist` 也不进 git，改不了它的组件，
  所以只能在打包好的 bundle 上做**定点的字符串替换**：每一条替换都要求目标串在文件里
  唯一出现，命中数不对就整体失败、不落盘（避免半修状态）。每条替换先看「已修好」的
  结果串在不在，在就跳过，所以重复跑是安全的。

  修的事（owner 2026-11-28，2026-12-03 按现在的 bundle 重写）：
  1. 新手引导里的三个登录步，全部换成本产品的站点：
     - 「YouTube」步 → 「哔哩哔哩」（`kr`）：登录态、登录/退出都走宿主的 `bilibili_*`；
     - 「登录 Spotify」步 → 「登录网易云音乐」（`Ar.spotify`）：走 `netease_*`；
     - 「登录 Apple Music」步 → 「登录 QQ 音乐」（`Ar.appleMusic`）：走 `qq_music_*`。
     引导沿用国内站点，账号页同时提供 YouTube（与 YouTube Music 共享）和 Spotify。
  2. 这几步底部按钮的文案：3.0 那份词条里 `accounts` 少了 `notNow`（CN 版新增三个站点时
     漏掉的），`a?l.continue:u.notNow` 取到 undefined，按钮就是个空白的灰圆。兜底成
     「跳过」（signedIn 时仍用词条里的「继续」）。
  3. 账号页第一行 `Bilibili` → `哔哩哔哩`，引导步里 row 名硬编码的 `YouTube` → `哔哩哔哩`。
  4. 账号页的「酷狗音乐」一行：词条是占位的空串（`finishInWindow:``,signingIn:{title:``…}`），
     行里只有个名字。登录状态和桌面扫码窗口状态分别取 `kugouSignedIn` 和 `kugouSigningIn`。

  这两件事（1 与 4）在 3.0.6/3.0.7 的流水线里丢过：`patch-companion.mjs` 只按
  `panel-patches.json` 打账号页/爱发电那批，引导步与酷狗词条不在表里。所以构建脚本
  （`tools/scripts/build-*.ps1`）在 `npm run build:release` 之后要跑一遍本脚本。

  用法：
    pwsh -File tools/scripts/patch-companion-onboarding.ps1                    # 改仓库 ui/dist
    pwsh -File tools/scripts/patch-companion-onboarding.ps1 -Path <file>       # 改指定 bundle
#>
param(
  [string]$Path = (Join-Path $PSScriptRoot '..\..\ui\dist\assets\companion-BB_QWF30.js')
)

$ErrorActionPreference = 'Stop'
$Path = (Resolve-Path -LiteralPath $Path).Path

$text = [IO.File]::ReadAllText($Path)

# 1. YouTube 引导步 → 哔哩哔哩（`kr`）
$krBefore = 'function kr({status:e,next:t,back:n}){let r=e?.youtubeSignedIn??!1,i=e?.youtubeSigningIn??!1,a=zn(e?.youtubeSignedIn!=null,me),o=Ln(r,pe),s=H(),c=s.accounts;'
$krAfter = 'function kr({status:e,next:t,back:n}){let r=e?.webLogins?.bilibili?.signedIn??!1,i=e?.webLogins?.bilibili?.signingIn??!1,a=zn(e?.webLogins?.bilibili?.signedIn!=null,()=>k(`bilibili_check`)),o=Ln(r,()=>k(`bilibili_sign_out`)),s=H(),c=s.accounts.bilibili;'
$rowBefore = 'title:`YouTube`'
$rowAfter = 'title:`哔哩哔哩`'
$krSignInBefore = 'onClick:()=>fe()'
$krSignInAfter = 'onClick:()=>k(`bilibili_sign_in`)'

# 2. Spotify / Apple Music 两步 → 网易云音乐 / QQ 音乐（`Ar`）
$stepsBefore = 'var Ar={spotify:{name:`Spotify`,app:`spotify`,glow:W.spotify,signedIn:e=>e?.spotifySignedIn,signingIn:e=>e?.spotifySigningIn??!1,check:_e,signIn:he,signOut:ge},appleMusic:{name:`Apple Music`,app:`music`,glow:W.music,signedIn:e=>e?.appleMusicSignedIn,signingIn:e=>e?.appleMusicSigningIn??!1,check:Se,signIn:P,signOut:ve}}'
$stepsAfter = 'var Ar={spotify:{name:`网易云音乐`,app:`netease`,glow:W.spotify,signedIn:e=>e?.webLogins?.netease?.signedIn??null,signingIn:e=>e?.webLogins?.netease?.signingIn??!1,check:()=>k(`netease_check`),signIn:()=>k(`netease_sign_in`),signOut:()=>k(`netease_sign_out`)},appleMusic:{name:`QQ 音乐`,app:`qqMusic`,glow:W.spotify,signedIn:e=>e?.webLogins?.qqMusic?.signedIn??null,signingIn:e=>e?.webLogins?.qqMusic?.signingIn??!1,check:()=>k(`qq_music_check`),signIn:()=>k(`qq_music_sign_in`),signOut:()=>k(`qq_music_sign_out`)}}'

# 这两步的文案跟着服务走：`d=l[e]` 取的是词条里以服务 id 命名的块，
# 而我们要的是 `accounts.netease` / `accounts.qqMusic`。
$wordsBefore = 'u=l.accounts,d=l[e];'
$wordsAfter = 'u=l.accounts,d=l.accounts[e===`spotify`?`netease`:`qqMusic`];'

# 3. 底部那颗按钮：词条里 accounts 没有 notNow，取不到就成了空按钮。
$notNowSiteBefore = 'children:a?l.continue:u.notNow}'
$notNowSiteAfter = 'children:a?l.continue:u.notNow||`跳过`}'
$notNowAccountBefore = 'children:r?s.continue:c.notNow}'
$notNowAccountAfter = 'children:r?s.continue:c.notNow||`跳过`}'

# 4. 名字
$nameBefore = 'ni={bilibili:{name:`Bilibili`,'
$nameAfter = 'ni={bilibili:{name:`哔哩哔哩`,'
$wordNameBefore = 'bilibili:{title:`Bilibili`,sub:`登录后'
$wordNameAfter = 'bilibili:{title:`哔哩哔哩`,sub:`登录后'

# 5. 账号页「酷狗音乐」一行的词条：现在是占位空串，补中文。
#    主程序打开酷狗官网的登录框，和酷我一样向面板报告窗口状态。
$kugouStepBefore = 'kugou:{name:`酷狗音乐`,app:`kugou`,glow:W.youtube,signIn:()=>k(`kugou_sign_in`),signOut:()=>k(`kugou_sign_out`),signingIn:()=>!1,words:()=>({finishInWindow:``,signingIn:{title:``,text:``}})}'
$kugouStepAfter = 'kugou:{name:`酷狗音乐`,app:`kugou`,glow:W.youtube,signIn:()=>k(`kugou_sign_in`),signOut:()=>k(`kugou_sign_out`),signingIn:e=>e?.kugouSigningIn??!1,words:()=>({title:`酷狗音乐`,sub:`登录后在卡车屏幕上播放自己的歌单和收藏。`,signIn:`登录`,signOut:`退出登录`,signedIn:`已登录`,notSignedIn:`未登录`,finishInWindow:`请在酷狗音乐窗口中完成登录`,signingIn:{title:`登录`,text:`请扫描酷狗音乐窗口中的二维码`}})}'

# 5b. 账号页「酷我音乐」一行（3.0.10 起）：宿主的 `kuwo_sign_in` / `kuwo_sign_out`（`app/src/main.rs`），
#     登录态与「正在登录」都由宿主的 status 答（`kuwoSignedIn` / `kuwoSigningIn`：数据层的 `/kuwo/health`
#     与它自己那个登录窗口）。这一行接在酷狗那行后面加，`ri`（行序）与 `De`（登录态）也要带上它。
$kuwoRow = ',kuwo:{name:`酷我音乐`,app:`kuwo`,glow:W.scan,signIn:()=>k(`kuwo_sign_in`),signOut:()=>k(`kuwo_sign_out`),signingIn:e=>e?.kuwoSigningIn??!1,words:()=>({title:`酷我音乐`,sub:`登录后在卡车屏幕上播放自己的歌单，以及账号能播放的歌曲。`,signIn:`登录`,signOut:`退出登录`,signedIn:`已登录`,notSignedIn:`未登录`,finishInWindow:`请在酷我窗口中完成登录`,signingIn:{title:`登录`,text:`请在酷我自己的窗口里登录`}})}'
$kuwoStepBefore = $kugouStepAfter
# 还原 vendor-300 的两个账号入口。仅在进入账号页时唤起尚未检查的播放器。
$originalRows = ',youtube:{name:`YouTube`,app:`youtube`,glow:W.youtube,signIn:fe,signOut:pe,signingIn:e=>e?.youtubeSigningIn??!1,words:e=>e.accounts},spotify:{name:`Spotify`,app:`spotify`,glow:W.spotify,signIn:he,signOut:ge,signingIn:e=>e?.spotifySigningIn??!1,words:e=>e.spotify}'
$kuwoStepAfter = $kugouStepAfter + $kuwoRow + $originalRows
$checksBefore = 'u=s===null&&!!l,d=Ln(c,o.signOut);return(0,R.jsx)(Z,{title:o.name,detail:u?void 0:l?'
$checksAfter = 'u=useAccountCheck(e,s===null&&!l),d=Ln(c,o.signOut);return(0,R.jsx)(Z,{title:o.name,detail:s===null&&!l?void 0:l?'
$kuwoCheckBefore = 'k(`kugou_check`).catch(()=>{}),k(`apple_music_check`)'
$kuwoCheckAfter = 'k(`kugou_check`).catch(()=>{}),k(`kuwo_check`).catch(()=>{}),k(`apple_music_check`)'


# 5c. 行序与登录态：`ri` 里加 `kuwo`，`De`（status → 登录态）里加 `kuwoSignedIn`，左栏摘要加「酷我音乐」。
$riBefore = 'ri=[`bilibili`,`netease`,`qqMusic`,`kugou`,`appleMusic`]'
$riAfter = 'ri=[`bilibili`,`netease`,`qqMusic`,`kugou`,`kuwo`,`youtube`,`spotify`,`appleMusic`]'
$signedBefore = 'kugou:typeof e?.kugouSignedIn===`boolean`?e.kugouSignedIn:null,appleMusic:'
$signedAfter = 'kugou:typeof e?.kugouSignedIn===`boolean`?e.kugouSignedIn:null,kuwo:typeof e?.kuwoSignedIn===`boolean`?e.kuwoSignedIn:null,youtube:typeof e?.youtubeSignedIn===`boolean`?e.youtubeSignedIn:null,spotify:typeof e?.spotifySignedIn===`boolean`?e.spotifySignedIn:null,appleMusic:'
$noneBefore = 'a.kugou===null&&a.appleMusic===null?'
$noneAfter = 'a.kugou===null&&a.kuwo===null&&a.youtube===null&&a.spotify===null&&a.appleMusic===null?'
$kuwoSummaryBefore = 'a.kugou&&`酷狗音乐`,a.appleMusic&&'
$kuwoSummaryAfter = 'a.kugou&&`酷狗音乐`,a.kuwo&&`酷我音乐`,a.youtube&&`YouTube`,a.spotify&&`Spotify`,a.appleMusic&&'

# 6. 「关于」页的版本号：3.0 那份从 lazy chunk `app-B1Rt6EbS.js` 的 `getVersion()` 取，
#    而 vendor 只发了 5 个文件、这个 chunk 不在，取不到就成了空行（`re()` 的 catch 给空串）。
#    改成问宿主：`app_version`（`app/src/main.rs`）答 Cargo.toml 里的版本，数字永远跟着包走。
$versionBefore = 'function re(){return O?D(()=>import(`./app-B1Rt6EbS.js`).then(e=>e.getVersion()),[]):Promise.resolve(`3.0.0-beta.1`)}'
$versionAfter = 'function re(){return k(`app_version`).catch(()=>``)}'

# 7. 左栏「账号」行后面的服务名里也有 `Bilibili`（账号页第一行改了名字，这串是另一处）。
$summaryBefore = 'a.bilibili&&`Bilibili`'
$summaryAfter = 'a.bilibili&&`哔哩哔哩`'

# 部分语言沿用旧版的 YouTube 词条。保留本地翻译，仅在缺少新站点提示时回退到英语。
$accountsBefore = 'function Dn(e){return Cn[e]??Cn.en_us}'
$accountsAfter = @'
// Closing the game releases the hidden players. Check again if a row loses its answer
// while the Accounts page stays open. A slow site must never appear to have signed out.
function useAccountCheck(service, pending) {
  const [expired, setExpired] = (0,h.useState)(false)
  ;(0,h.useEffect)(() => {
    setExpired(false)
    if (!pending) return
    const check = {youtube: me, spotify: _e, appleMusic: Se}[service]
    if (check) check().catch(() => {})
    // The same timeout as onboarding. Offer manual sign-in without claiming a result.
    const timer = window.setTimeout(() => setExpired(true), Rn)
    return () => window.clearTimeout(timer)
  }, [service, pending])
  return pending && !expired
}
for (const [code, {accounts: a}] of Object.entries(Cn)) {
  a.notNow ??= ({zh_cn: '跳过', zh_tw: '略過'})[code] ?? 'Skip'
  for (const site of ['bilibili', 'netease', 'qqMusic']) {
    const fallback = Cn.en_us.accounts[site]
    a[site] ??= {...fallback, notNow: a.notNow, signIn: a.signIn, signOut: a.signOut, signedIn: a.signedIn,
      notSignedIn: a.notSignedIn, signingIn: {...fallback.signingIn, title: a.signIn}}
  }
  a.bilibili.notNow ??= a.notNow
}
'@
$accountsAfter = $accountsAfter.Replace("`r`n", "`n") + $accountsBefore

$edits = @(
  @{ what = '补全账号引导和登录提示的缺失词条'; before = $accountsBefore; after = $accountsAfter },
  @{ what = '引导步 YouTube → 哔哩哔哩'; before = $krBefore; after = $krAfter },
  @{ what = '引导步的 row 名 YouTube → 哔哩哔哩'; before = $rowBefore; after = $rowAfter },
  @{ what = '引导步的登录动作 → bilibili_sign_in'; before = $krSignInBefore; after = $krSignInAfter },
  @{ what = '引导两步 Spotify/Apple Music → 网易云音乐/QQ 音乐'; before = $stepsBefore; after = $stepsAfter },
  @{ what = '两步的文案取 accounts.netease / accounts.qqMusic'; before = $wordsBefore; after = $wordsAfter },
  @{ what = '服务登录步的按钮兜底文案'; before = $notNowSiteBefore; after = $notNowSiteAfter },
  @{ what = '哔哩哔哩登录步的按钮兜底文案'; before = $notNowAccountBefore; after = $notNowAccountAfter },
  @{ what = '账号页 Bilibili → 哔哩哔哩'; before = $nameBefore; after = $nameAfter },
  @{ what = '哔哩哔哩引导预览'; before = 'return K(`youtube`,W.youtube,i?'; after = 'return K(`bilibili`,W.youtube,i?' },
  @{ what = '哔哩哔哩账号预览'; before = 'name:`哔哩哔哩`,app:`youtube`'; after = 'name:`哔哩哔哩`,app:`bilibili`' },
  @{ what = '网易云音乐账号预览'; before = 'app:`spotify`,glow:W.spotify,signIn:()=>k(`netease_sign_in`)'; after = 'app:`netease`,glow:W.spotify,signIn:()=>k(`netease_sign_in`)' },
  @{ what = 'QQ 音乐账号预览'; before = 'app:`youtubeMusic`,glow:W.spotify,signIn:()=>k(`qq_music_sign_in`)'; after = 'app:`qqMusic`,glow:W.spotify,signIn:()=>k(`qq_music_sign_in`)' },
  @{ what = '检查 YouTube 和 Spotify 登录态'; before = $checksBefore; after = $checksAfter },
  @{ what = '检查酷我音乐登录态'; before = $kuwoCheckBefore; after = $kuwoCheckAfter },
  @{ what = '账号页词条 Bilibili → 哔哩哔哩'; before = $wordNameBefore; after = $wordNameAfter },
  @{ what = '账号页酷狗音乐一行的词条'; before = $kugouStepBefore; after = $kugouStepAfter },
  @{ what = '账号页加酷我音乐、YouTube 和 Spotify'; before = $kuwoStepBefore; after = $kuwoStepAfter },
  @{ what = '账号页行序'; before = $riBefore; after = $riAfter },
  @{ what = '账号页登录态'; before = $signedBefore; after = $signedAfter },
  @{ what = '左栏账号摘要的空判断'; before = $noneBefore; after = $noneAfter },
  @{ what = '左栏账号摘要'; before = $kuwoSummaryBefore; after = $kuwoSummaryAfter },
  @{ what = '「关于」页的版本号问宿主'; before = $versionBefore; after = $versionAfter },
  @{ what = '左栏账号摘要 Bilibili → 哔哩哔哩'; before = $summaryBefore; after = $summaryAfter }
)

foreach ($edit in $edits) {
  # 已经打过的（`after` 就在文件里）跳过，所以从原版或者打了一半的都能接着打。
  if ($text.Contains($edit.after)) {
    Write-Output "已是：$($edit.what)"
    continue
  }
  $hits = ([regex]::Matches($text, [regex]::Escape($edit.before))).Count
  if ($hits -ne 1) {
    throw "「$($edit.what)」的目标串命中 $hits 次（应为 1），补丁未写入。bundle 可能换过版本。"
  }
  $text = $text.Replace($edit.before, $edit.after)
  Write-Output "改好：$($edit.what)"
}

[IO.File]::WriteAllText($Path, $text, (New-Object System.Text.UTF8Encoding($false)))
Write-Output "写入 $Path（$((Get-Item -LiteralPath $Path).Length) 字节）"

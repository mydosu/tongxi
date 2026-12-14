# 取小样进程内存：Working Set 与 Private Bytes（MB），隔 $Gap 秒取 $N 次。
param([int]$N = 3, [int]$Gap = 3, [string]$Tag = '')
for ($i = 0; $i -lt $N; $i++) {
  $p = Get-Process tongxi-gpui-sample -ErrorAction Stop
  '{0} WS {1:N1} MB  Private {2:N1} MB' -f $Tag, ($p.WorkingSet64 / 1MB), ($p.PrivateMemorySize64 / 1MB)
  if ($i -lt $N - 1) { Start-Sleep -Seconds $Gap }
}

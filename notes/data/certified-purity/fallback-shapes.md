| project | arm | wall s | speedup vs tip (paired) | instructions | peak tree RSS MB | RSS vs tip | output = tip |
|---|---|---|---|---|---|---|---|
| t3code-server | tip | 3.55 | 1.00x | 83.8G | 1891 | 0% | yes |
| t3code-server | seqc | 1.70 | 2.10x | 76.6G | 1598 | -16% | yes |
| t3code-server | seqm | 5.24 | 0.68x | 160.8G | 1888 | -0% | yes |
| t3code-server | racec | 1.82 | 1.98x | 145.2G | 2950 | 56% | yes |
| t3code-server | racem | 3.74 | 0.94x | 180.2G | 3566 | 89% | yes |
| mikro-orm | tip | 2.72 | 1.00x | 65.7G | 1690 | 0% | yes |
| mikro-orm | seqc | 0.81 | 3.34x | 63.1G | 1629 | -4% | yes |
| mikro-orm | seqm | 3.50 | 0.77x | 129.1G | 1696 | 0% | yes |
| mikro-orm | racec | 1.00 | 2.72x | 82.3G | 2199 | 30% | yes |
| mikro-orm | racem | 2.85 | 0.95x | 124.3G | 3106 | 84% | yes |
| vscode | tip | 3.90 | 1.00x | 91.3G | 2431 | 0% | yes |
| vscode | seqc | 1.14 | 3.44x | 86.0G | 2038 | -16% | yes |
| vscode | seqm | 4.99 | 0.78x | 177.4G | 2431 | 0% | yes |
| vscode | racec | 1.56 | 2.50x | 122.4G | 3568 | 47% | yes |
| vscode | racem | 4.28 | 0.91x | 176.5G | 4340 | 79% | yes |
| lobehub | tip | 11.38 | 1.00x | 350.8G | 4461 | 0% | yes |
| lobehub | seqc | 5.61 | 2.03x | 632.0G | 6492 | 46% | yes |
| lobehub | seqm | 16.95 | 0.67x | 984.4G | 6527 | 46% | yes |
| lobehub | racec | 6.20 | 1.83x | 706.8G | 8793 | 97% | yes |
| lobehub | racem | 11.95 | 0.95x | 875.5G | 9911 | 122% | yes |

geomean speedup tip: 1.00x over 4 projects
geomean speedup seqc: 2.64x over 4 projects
geomean speedup seqm: 0.72x over 4 projects
geomean speedup racec: 2.23x over 4 projects
geomean speedup racem: 0.94x over 4 projects

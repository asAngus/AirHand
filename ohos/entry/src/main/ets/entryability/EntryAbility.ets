import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { AirhandController } from '../model/AirhandController';

export default class EntryAbility extends UIAbility {
  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0420, 'AirhandAbility', 'EntryAbility onCreate');
    AirhandController.get().init(this.context);
  }

  onDestroy(): void {
    hilog.info(0x0420, 'AirhandAbility', 'EntryAbility onDestroy');
    AirhandController.get().shutdown();
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(0x0420, 'AirhandAbility', 'Failed to load Index: %{public}s', JSON.stringify(err));
        return;
      }
      windowStage.getMainWindow().then((win) => {
        win.setWindowSystemBarProperties({
          statusBarColor: '#0F1219',
          statusBarContentColor: '#E6EAF2',
          navigationBarColor: '#0F1219',
          navigationBarContentColor: '#E6EAF2',
        }).catch(() => {});
      }).catch(() => {});
    });
  }
}

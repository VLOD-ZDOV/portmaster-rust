import { ChangeDetectionStrategy, ChangeDetectorRef, Component, DestroyRef, HostBinding, OnDestroy, OnInit, inject } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { UiPreferencesService } from 'src/app/services';

@Component({
  selector: 'app-side-dash',
  templateUrl: './side-dash.html',
  styleUrls: ['./side-dash.scss'],
  changeDetection: ChangeDetectionStrategy.OnPush,
})
export class SideDashComponent implements OnInit, OnDestroy {
  private readonly uiPrefs = inject(UiPreferencesService);
  private readonly cdr = inject(ChangeDetectorRef);
  private readonly destroyRef = inject(DestroyRef);

  /** Whether or not a SPN account login is required */
  spnLoginRequired = false;

  @HostBinding('style.width.px')
  width = this.uiPrefs.sidebarWidth;

  private resizing = false;
  private startX = 0;
  private startWidth = 340;

  private readonly onMouseMove = (event: MouseEvent) => {
    if (!this.resizing) {
      return;
    }
    const delta = event.clientX - this.startX;
    const next = Math.max(260, Math.min(600, this.startWidth + delta));
    this.width = next;
    this.cdr.markForCheck();
  };

  private readonly onMouseUp = () => {
    if (!this.resizing) {
      return;
    }
    this.resizing = false;
    window.removeEventListener('mousemove', this.onMouseMove);
    window.removeEventListener('mouseup', this.onMouseUp);
    this.uiPrefs.setSidebarWidth(this.width);
  };

  ngOnInit(): void {
    this.uiPrefs.sidebarWidth$
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(w => {
        if (!this.resizing) {
          this.width = w;
          this.cdr.markForCheck();
        }
      });
  }

  ngOnDestroy(): void {
    window.removeEventListener('mousemove', this.onMouseMove);
    window.removeEventListener('mouseup', this.onMouseUp);
  }

  startResize(event: MouseEvent): void {
    event.preventDefault();
    event.stopPropagation();
    this.resizing = true;
    this.startX = event.clientX;
    this.startWidth = this.width;
    window.addEventListener('mousemove', this.onMouseMove);
    window.addEventListener('mouseup', this.onMouseUp);
  }
}

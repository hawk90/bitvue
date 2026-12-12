/**
 * CropDialog (components/panels/CropDialog.tsx): starts from the crop in effect, clamps input to
 * non-negative integers (negative, empty, text, decimals), Reset only resets the fields, Apply
 * sends all four sides, Cancel and a click on the backdrop (not on the dialog) cancel, and the
 * refusal message is shown as an alert.
 */
import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { CropDialog, type CropValues } from "@/components/panels/CropDialog";

const NONE: CropValues = { left: 0, right: 0, top: 0, bottom: 0 };

function mount(current: CropValues = NONE, error?: string | null) {
  const onConfirm = vi.fn();
  const onCancel = vi.fn();
  const utils = render(
    <CropDialog
      current={current}
      onConfirm={onConfirm}
      onCancel={onCancel}
      error={error}
    />,
  );
  return { ...utils, onConfirm, onCancel };
}

const field = (side: string) => screen.getByLabelText(side) as HTMLInputElement;

describe("CropDialog", () => {
  it("starts from the crop in effect", () => {
    mount({ left: 1, right: 2, top: 3, bottom: 4 });
    expect(field("Left")).toHaveValue(1);
    expect(field("Right")).toHaveValue(2);
    expect(field("Top")).toHaveValue(3);
    expect(field("Bottom")).toHaveValue(4);
  });

  it("Apply sends the four sides as entered", () => {
    const { onConfirm } = mount();
    fireEvent.change(field("Top"), { target: { value: "8" } });
    fireEvent.change(field("Bottom"), { target: { value: "0" } });
    fireEvent.change(field("Left"), { target: { value: "16" } });
    fireEvent.change(field("Right"), { target: { value: "1" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(onConfirm).toHaveBeenCalledWith({
      left: 16,
      right: 1,
      top: 8,
      bottom: 0,
    });
  });

  it.each([
    ["-5", 0],
    ["", 0],
    ["abc", 0],
    ["3.9", 3],
    ["0", 0],
    ["16384", 16384],
  ])("input %j becomes %i", (raw, expected) => {
    const { onConfirm } = mount({ left: 7, right: 7, top: 7, bottom: 7 });
    fireEvent.change(field("Left"), { target: { value: raw } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(onConfirm.mock.calls[0][0].left).toBe(expected);
  });

  it("Reset zeroes the fields but applies nothing until Apply", () => {
    const { onConfirm, onCancel } = mount({
      left: 1,
      right: 2,
      top: 3,
      bottom: 4,
    });
    fireEvent.click(screen.getByRole("button", { name: "Reset" }));
    expect(onConfirm).not.toHaveBeenCalled();
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(onConfirm).toHaveBeenCalledWith(NONE);
  });

  it("Cancel and a click on the backdrop cancel; a click inside the dialog does not", () => {
    const { onCancel, container } = mount();
    fireEvent.click(screen.getByRole("dialog"));
    fireEvent.click(field("Top"));
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(container.querySelector(".yuv-diff-dialog-overlay")!);
    expect(onCancel).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledTimes(2);
  });

  it("shows the refusal as an alert, nothing without one", () => {
    const { rerender } = mount(NONE, "crop leaves nothing of a 16x16 frame");
    expect(screen.getByRole("alert")).toHaveTextContent(
      "crop leaves nothing of a 16x16 frame",
    );
    rerender(
      <CropDialog current={NONE} onConfirm={vi.fn()} onCancel={vi.fn()} />,
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("an empty-string error shows no alert", () => {
    mount(NONE, "");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

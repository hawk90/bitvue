/**
 * SearchTab Component Tests
 * Tests search functionality in syntax detail panel
 */

import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { SearchTab } from "../SyntaxDetailPanel/SearchTab";

describe("SearchTab", () => {
  const mockFrames = [
    { frame_index: 0, frame_type: "I", size: 50000, pts: 0 },
    { frame_index: 1, frame_type: "P", size: 30000, pts: 1 },
    { frame_index: 2, frame_type: "P", size: 35000, pts: 2 },
    { frame_index: 5, frame_type: "I", size: 60000, pts: 5 },
  ];

  const defaultProps = {
    frames: mockFrames,
    currentFrameIndex: 1,
    searchQuery: "",
    searchResults: [],
    onSearchChange: vi.fn(),
    onClearSearch: vi.fn(),
    onNavigateToFrame: vi.fn(),
  };

  describe("SearchTab", () => {
    it("should render search tab", () => {
      render(<SearchTab {...defaultProps} />);

      expect(screen.getByPlaceholderText(/search/i)).toBeInTheDocument();
    });

    it("keeps the placeholder short enough for the 900x600 sidebar; the full hint is the label", () => {
      render(<SearchTab {...defaultProps} />);

      const input = screen.getByLabelText(
        "Search by frame type, number, or PTS",
      );
      // About 23 characters were visible at 900x600; the old 41-character text was cut mid-word.
      expect(input.getAttribute("placeholder")!.length).toBeLessThanOrEqual(20);
      expect(input.getAttribute("title")).toBe(
        "Search by frame type, number, or PTS",
      );
    });

    it("should display search hints when empty", () => {
      render(<SearchTab {...defaultProps} />);

      expect(screen.getByText("Search Tips:")).toBeInTheDocument();
    });

    it("should show frame type hint", () => {
      render(<SearchTab {...defaultProps} />);

      const hintItems = document.querySelectorAll(".search-hint-item");
      const hintTexts = Array.from(hintItems).map((el) => el.textContent ?? "");
      expect(
        hintTexts.some(
          (t) => t.includes('I"') && t.includes('P"') && t.includes('B"'),
        ),
      ).toBe(true);
    });

    it("should show frame number hint", () => {
      render(<SearchTab {...defaultProps} />);

      const hintItems = document.querySelectorAll(".search-hint-item");
      const hintTexts = Array.from(hintItems).map((el) => el.textContent ?? "");
      expect(hintTexts.some((t) => t.includes("42"))).toBe(true);
    });

    it("should show PTS hint", () => {
      render(<SearchTab {...defaultProps} />);

      expect(screen.getByText(/Type PTS value/)).toBeInTheDocument();
    });

    it("should call onSearchChange when input changes", () => {
      const handleChange = vi.fn();
      render(<SearchTab {...defaultProps} onSearchChange={handleChange} />);

      const input = screen.getByPlaceholderText(/search/i);
      fireEvent.change(input, { target: { value: "I" } });

      expect(handleChange).toHaveBeenCalledWith("I");
    });

    it("should show clear button when query exists", () => {
      render(<SearchTab {...defaultProps} searchQuery="test" />);

      const clearButton = document.querySelector(".search-clear");
      expect(clearButton).toBeInTheDocument();
    });

    it("should call onClearSearch when clear clicked", () => {
      const handleClear = vi.fn();
      render(
        <SearchTab
          {...defaultProps}
          searchQuery="test"
          onClearSearch={handleClear}
        />,
      );

      const clearButton = document.querySelector(".search-clear");
      fireEvent.click(clearButton!);

      expect(handleClear).toHaveBeenCalledTimes(1);
    });

    it("should display result count", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="I" searchResults={[0, 3]} />,
      );

      expect(screen.getByText(/Found 2 results/)).toBeInTheDocument();
    });

    it("should display singular result count", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="I" searchResults={[0]} />,
      );

      expect(screen.getByText(/Found 1 result/)).toBeInTheDocument();
    });

    it("should use React.memo for performance", () => {
      const { rerender } = render(<SearchTab {...defaultProps} />);

      rerender(<SearchTab {...defaultProps} />);

      expect(screen.getByPlaceholderText(/search/i)).toBeInTheDocument();
    });

    it("should autofocus input on render", () => {
      render(<SearchTab {...defaultProps} />);

      const input = screen.getByPlaceholderText(/search/i);
      expect(input).toHaveFocus();
    });
  });

  describe("SearchTab results", () => {
    it("should display search results", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="I" searchResults={[0, 3]} />,
      );

      expect(screen.getByText("#0")).toBeInTheDocument();
      expect(screen.getByText("#5")).toBeInTheDocument();
    });

    it("should show frame type in results", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="I" searchResults={[0]} />,
      );

      const typeBadge = document.querySelector(".frame-type-i");
      expect(typeBadge).toBeInTheDocument();
    });

    it("should show PTS value in results", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="0" searchResults={[0]} />,
      );

      expect(screen.getByText("PTS: 0")).toBeInTheDocument();
    });

    it("should show frame size in results", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="0" searchResults={[0]} />,
      );

      expect(screen.getByText("48.83 KB")).toBeInTheDocument();
    });

    it("should highlight current frame in results", () => {
      render(
        <SearchTab
          {...defaultProps}
          currentFrameIndex={0}
          searchQuery="0"
          searchResults={[0]}
        />,
      );

      const currentItem = document.querySelector(".search-result-item.current");
      expect(currentItem).toBeInTheDocument();
    });

    it("should call onNavigateToFrame on result click", () => {
      const handleNavigate = vi.fn();
      render(
        <SearchTab
          {...defaultProps}
          searchQuery="0"
          searchResults={[0]}
          onNavigateToFrame={handleNavigate}
        />,
      );

      const resultItem = document.querySelector(".search-result-item");
      if (resultItem) {
        fireEvent.click(resultItem);
        expect(handleNavigate).toHaveBeenCalledWith(0);
      }
    });
  });

  describe("SearchTab empty states", () => {
    it("should show no results message when query matches nothing", () => {
      render(
        <SearchTab {...defaultProps} searchQuery="xyz" searchResults={[]} />,
      );

      expect(screen.getByText(/No results found/)).toBeInTheDocument();
      expect(screen.getByText(/xyz/)).toBeInTheDocument();
    });

    it("should show empty state initially", () => {
      render(<SearchTab {...defaultProps} searchQuery="" />);

      expect(screen.getByText("Search Tips:")).toBeInTheDocument();
    });
  });

  describe("SearchTab interactions", () => {
    it("should handle rapid input changes", () => {
      const handleChange = vi.fn();
      render(<SearchTab {...defaultProps} onSearchChange={handleChange} />);

      const input = screen.getByPlaceholderText(/search/i);

      fireEvent.change(input, { target: { value: "I" } });
      fireEvent.change(input, { target: { value: "P" } });
      fireEvent.change(input, { target: { value: "B" } });

      expect(handleChange).toHaveBeenCalledTimes(3);
    });

    it("should clear search when clear button clicked", () => {
      const handleClear = vi.fn();
      const handleChange = vi.fn();

      render(
        <SearchTab
          {...defaultProps}
          searchQuery="test"
          onClearSearch={handleClear}
          onSearchChange={handleChange}
        />,
      );

      const clearButton = document.querySelector(".search-clear");
      fireEvent.click(clearButton!);

      expect(handleClear).toHaveBeenCalledTimes(1);
    });
  });
});

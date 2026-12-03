describe :language___LINE__, shared: true do
  before :each do
    CodeLoadingSpecs.spec_setup
    @path = File.expand_path("line_fixture.rb", CODE_LOADING_DIR)
  end

  after :each do
    CodeLoadingSpecs.spec_cleanup
  end

  it "equals the line number of the text in a loaded file" do
    NATFIXME 'equals the line number of the text in a loaded file', exception: NoMethodError, condition: MSpec.current.state.description == 'The __LINE__ pseudo-variable equals the line number of the text in a loaded file' do
      @object.send(@method, @path).should == true
      ScratchPad.recorded.should == [1, 5]
    end
  end
end
